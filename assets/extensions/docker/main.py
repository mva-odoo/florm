"""The Docker extension of Florm: the containers and the compose file of the project, on a screen
of its own (a tab, refreshed while it is open) and from the palette (extension.toml); what lasts or
shows something (logs, up, a shell) in Florm's terminal."""

import json
import os
import tempfile
import threading
import time

import docker_lib
import florm


def T(fr, en):
    return en if florm.info.get("lang") == "en" else fr


def _fail(e):
    florm.message(T("Docker : ", "Docker: ") + str(e), "error")


def _quiet(argv, done):
    """`argv` run (no terminal: it is quick), `done` said in the status bar."""
    try:
        docker_lib.run(argv)
        florm.status(done)
    except docker_lib.DockerError as e:
        _fail(e)


@florm.command("containers")
def containers(ctx):
    try:
        items = docker_lib.containers()
    except docker_lib.DockerError as e:
        _fail(e)
        return
    if not items:
        florm.message(T("Aucun conteneur (docker ps -a est vide)", "No container (docker ps -a is empty)"))
        return
    k = florm.pick([docker_lib.label(c) for c in items], T("Conteneurs Docker", "Docker containers"))
    if k is None:
        return
    c = items[k]
    name = c["name"]
    running = c["state"] in ("running", "restarting", "paused")
    actions = [
        ("logs", T("Logs (suivre)", "Logs (follow)"), f"docker logs -f --tail 200 {name}"),
    ]
    if running:
        actions += [
            ("shell", T("Shell dans le conteneur", "Shell in the container"), "bash, sinon sh"),
            ("restart", T("Redémarrer", "Restart"), f"docker restart {name}"),
            ("stop", T("Arrêter", "Stop"), f"docker stop {name}"),
        ]
    else:
        actions.append(("start", T("Démarrer", "Start"), f"docker start {name}"))
    actions += [
        ("inspect", T("Inspecter (JSON)", "Inspect (JSON)"), f"docker inspect {name}"),
        ("rm", T("Supprimer…", "Remove…"), f"docker rm {name}"),
    ]
    a = florm.pick([(label, detail) for _, label, detail in actions], f"{docker_lib.symbol(c['state'])} {name}")
    if a is None:
        return
    what = actions[a][0]
    if what == "logs":
        florm.terminal(f"docker logs -f --tail 200 {name}")
    elif what == "shell":
        florm.terminal(docker_lib.shell_line(f"docker exec -it {name}"))
    elif what in ("restart", "stop", "start"):
        florm.status(f"docker {what} {name}…")
        _quiet(["docker", what, name], {"restart": T(f"{name} redémarré", f"{name} restarted"), "stop": T(f"{name} arrêté", f"{name} stopped"), "start": T(f"{name} démarré", f"{name} started")}[what])
    elif what == "inspect":
        try:
            data = json.loads(docker_lib.run(["docker", "inspect", name]))
        except (docker_lib.DockerError, ValueError) as e:
            _fail(e)
            return
        path = os.path.join(tempfile.gettempdir(), f"docker-inspect-{name}.json")
        with open(path, "w", encoding="utf-8") as f:
            json.dump(data, f, indent=2)
        florm.open(path)
    elif what == "rm":
        sure = florm.pick([T(f"Oui, supprimer {name}", f"Yes, remove {name}"), T("Annuler", "Cancel")], T("Supprimer le conteneur ?", "Remove the container?"))
        if sure == 0:
            _quiet(["docker", "rm", "-f", name] if running else ["docker", "rm", name], T(f"{name} supprimé", f"{name} removed"))


@florm.command("compose")
def compose(ctx):
    file = docker_lib.compose_file(ctx.file or ctx.root, ctx.root) or docker_lib.compose_file(ctx.root, ctx.root)
    if not file:
        florm.message(T("Pas de compose.yml ni de docker-compose.yml dans le projet", "No compose.yml nor docker-compose.yml in the project"), "warning")
        return
    base = docker_lib.compose_argv()
    rel = os.path.relpath(file, ctx.root) if ctx.root else file
    actions = [
        ("up", T("Démarrer (up -d)", "Start (up -d)"), "up -d"),
        ("logs", T("Logs (suivre)", "Logs (follow)"), "logs -f --tail 200"),
        ("ps", T("État des services (ps)", "State of the services (ps)"), "ps"),
        ("restart", T("Redémarrer un service…", "Restart a service…"), "restart"),
        ("shell", T("Shell dans un service…", "Shell in a service…"), "exec"),
        ("build", T("Construire les images (build)", "Build the images (build)"), "build"),
        ("pull", T("Mettre à jour les images (pull)", "Update the images (pull)"), "pull"),
        ("down", T("Arrêter et retirer (down)", "Stop and remove (down)"), "down"),
    ]
    a = florm.pick([(label, detail) for _, label, detail in actions], "compose · " + rel)
    if a is None:
        return
    what = actions[a][0]
    line = lambda *args: docker_lib.compose_line(base, file, *args)
    if what in ("up", "ps", "build", "pull", "down"):
        florm.terminal(line(*actions[a][2].split()))
        return
    try:
        names = docker_lib.services(file, base)
    except docker_lib.DockerError as e:
        _fail(e)
        return
    choices = names if what == "shell" else [T("tous les services", "all the services")] + names
    k = florm.pick(choices, actions[a][1].rstrip("…"))
    if k is None:
        return
    service = choices[k] if what == "shell" or k > 0 else None
    if what == "logs":
        florm.terminal(line("logs", "-f", "--tail", "200", *([service] if service else [])))
    elif what == "restart":
        florm.terminal(line("restart", *([service] if service else [])))
    elif what == "shell":
        florm.terminal(docker_lib.shell_line(line("exec", service)))


# ------------------------------------------------------------------ the screen
#
# Docker is read on a thread of its own (`_fetcher`): the screen is drawn from what was read last,
# so that opening it and clicking answer at once; a click wakes the reader up.

SCREEN = "docker"
REFRESH = 3  # seconds between two readings while the screen is open
_screen = {"root": None, "open": False, "thread": None, "last": None}
_data = {"items": None, "error": "", "services": {}, "files": []}  # what Docker said last
_busy = {}  # container or "file\tservice" → what is being done to it ("stopping…")
_wake = threading.Event()
_lock = threading.RLock()


def _state_file():
    base = os.environ.get("LOCALAPPDATA") if os.name == "nt" else os.environ.get("XDG_STATE_HOME") or os.path.expanduser("~/.local/state")
    return os.path.join(base or tempfile.gettempdir(), "florm", "docker.json")


def _known():
    """The compose files added by hand (« + compose »), kept between two starts."""
    try:
        with open(_state_file(), encoding="utf-8") as f:
            return [p for p in json.load(f).get("compose", []) if isinstance(p, str)]
    except (OSError, ValueError):
        return []


def _set_known(files):
    path = _state_file()
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="utf-8") as f:
        json.dump({"compose": files}, f, indent=1)


def _fetch():
    """What Docker says now, kept in `_data` (the services of a compose file read again only when
    the file changed)."""
    try:
        items, error = docker_lib.containers(), ""
    except docker_lib.DockerError as e:
        items, error = [], str(e)
    projects = docker_lib.compose_projects(items)
    root = _screen["root"]
    files = []
    for f in docker_lib.compose_files_in(root) + _known() + list(projects):
        if f not in files and os.path.isfile(f):
            files.append(f)
    services = dict(_data["services"])
    for f in files:
        try:
            mtime = os.path.getmtime(f)
        except OSError:
            continue
        if services.get(f, (None,))[0] != mtime:
            try:
                services[f] = (mtime, docker_lib.services(f), "")
            except docker_lib.DockerError as e:
                services[f] = (mtime, [], str(e))
    with _lock:
        _data.update(items=items, error=error, services=services, files=[(f, projects.get(f)) for f in files])


def _fetcher():
    while True:
        _wake.wait(REFRESH)
        _wake.clear()
        if not _screen["open"]:
            continue
        try:
            _fetch()
            _screen["open"] = _draw()
        except Exception as e:  # Florm gone, or Docker in a strange state: tried again later
            print(f"refresh: {e}")


def _short(path):
    root = _screen["root"]
    if root and os.path.abspath(path).startswith(os.path.abspath(root) + os.sep):
        return os.path.relpath(path, root)
    home = os.path.expanduser("~")
    return "~" + path[len(home):] if path.startswith(home + os.sep) else path


def _container_buttons(name, running):
    b = [florm.button(T("Logs", "Logs"), "logs", name, f"docker logs -f --tail 200 {name}")]
    if running:
        b += [
            florm.button(T("Shell", "Shell"), "shell", name, T("Un shell dans le conteneur (bash, sinon sh)", "A shell in the container (bash, else sh)")),
            florm.button("⟳", "restart", name, T("Redémarrer", "Restart")),
            florm.button("■", "stop", name, T("Arrêter", "Stop")),
        ]
    else:
        b.append(florm.button("▶", "start", name, T("Démarrer", "Start"), "green"))
    b += [
        florm.button("{ }", "inspect", name, T("Inspecter (le JSON dans un onglet)", "Inspect (the JSON in a tab)")),
        florm.button("🗑", "rm", name, T("Supprimer…", "Remove…"), "red"),
    ]
    return b


def _row_state(key, state):
    """(symbol, color) of a row, « … » while something is done to it."""
    if key in _busy:
        return "…", "yellow"
    return docker_lib.symbol(state), docker_lib.color(state)


def _compose_section(file, items):
    mtime, names, error = _data["services"].get(file, (None, [], ""))
    mine = [c for c in items if docker_lib.of_compose(c, file)]
    rows = []
    for svc in names + sorted({c["service"] for c in mine} - set(names) - {""}):
        c = next((c for c in mine if c["service"] == svc), None)
        state = c["state"] if c else ""
        running = state in ("running", "restarting", "paused")
        key = file + "\t" + svc
        sym, col = _row_state(key, state)
        detail = " · ".join(x for x in (c["name"], c["status"], c["ports"]) if x) if c else T("pas créé", "not created")
        if key in _busy:
            detail = _busy[key] + " · " + detail
        b = [florm.button("Logs", "c_logs", key, T("Logs du service (suivis)", "Logs of the service (followed)"))]
        if running:
            b += [
                florm.button("Shell", "c_shell", key, T("Un shell dans le service", "A shell in the service")),
                florm.button("⟳", "c_restart", key, T("Redémarrer le service", "Restart the service")),
                florm.button("■", "c_stop", key, T("Arrêter le service", "Stop the service")),
            ]
        else:
            b.append(florm.button("▶", "c_start", key, T("Démarrer le service (up -d)", "Start the service (up -d)"), "green"))
        b.append(florm.button(">_ ipdb", "c_fg", key, T("Le relancer au premier plan dans le terminal : un ipdb (ou pdb) s'y arrête et attend tes commandes. Ctrl+C l'arrête.", "Run it again in the foreground in the terminal: an ipdb (or pdb) stops there and waits for your commands. Ctrl+C stops it.")))
        if c:
            b.append(florm.button("🗑", "c_rm", key, T("Supprimer le conteneur du service…", "Remove the container of the service…"), "red"))
        rows.append(florm.row(svc, detail, sym, col, b))
    up = sum(1 for c in mine if c["state"] == "running")
    title = f"compose · {_short(file)}" + (f"   {up}/{len(rows)} ●" if rows else "") + (f"   {_busy[file]}" if file in _busy else "")
    buttons = [
        florm.button("▶ up -d", "c_up", file, T("Démarrer tous les services (dans le terminal)", "Start every service (in the terminal)"), "green"),
        florm.button("⟳", "c_restart_all", file, T("Redémarrer tous les services", "Restart every service")),
        florm.button("■ down", "c_down", file, T("Arrêter et retirer les services (dans le terminal)", "Stop and remove the services (in the terminal)")),
        florm.button("build", "c_build", file, T("Construire les images (dans le terminal)", "Build the images (in the terminal)")),
        florm.button("pull", "c_pull", file, T("Mettre à jour les images (dans le terminal)", "Update the images (in the terminal)")),
        florm.button("Logs", "c_logs", file + "\t", T("Logs de tous les services (suivis)", "Logs of every service (followed)")),
        florm.button("📄", "c_open", file, T("Ouvrir le fichier compose", "Open the compose file")),
        florm.button("🗑", "c_rm_all", file, T("Supprimer les conteneurs (et les volumes, au choix)…", "Remove the containers (and the volumes, if you choose)…"), "red"),
    ]
    if file in _known():
        buttons.append(florm.button("×", "c_forget", file, T("Ne plus montrer ce fichier ici", "Do not show this file here any more")))
    empty = T("compose : ", "compose: ") + error if error else T("Aucun service dans le fichier", "No service in the file")
    return florm.section(title, rows, empty, buttons), mine


def _draw(show=False):
    """The screen built from what Docker said last, and sent. False when its tab is closed."""
    with _lock:
        toolbar = [
            florm.button(T("⟳ Rafraîchir", "⟳ Refresh"), "refresh", tip=T(f"Rafraîchi tout seul toutes les {REFRESH} s", f"Refreshed by itself every {REFRESH} s")),
            florm.button(T("+ compose…", "+ compose…"), "c_add", tip=T("Montrer ici un fichier compose d'ailleurs (son chemin)", "Show here a compose file from elsewhere (its path)")),
        ]
        sections, note, note_color = [], "", ""
        items = _data["items"]
        if items is None:
            note, note_color = T("Lecture de Docker…", "Reading Docker…"), "gray"
            items = []
        elif _data["error"]:
            note, note_color = T("Docker ne répond pas : ", "Docker does not answer: ") + _data["error"], "red"
        shown = []
        for file, _project in _data["files"]:
            section, mine = _compose_section(file, items)
            sections.append(section)
            shown += mine
        rest = [c for c in items if c not in shown]
        rows = []
        for c in rest:
            running = c["state"] in ("running", "restarting", "paused")
            sym, col = _row_state(c["name"], c["state"])
            where = f"{c['project']} › {c['service']}" if c["project"] and c["service"] else ""
            detail = " · ".join(x for x in (_busy.get(c["name"], ""), where, c["image"], c["status"], c["ports"]) if x)
            rows.append(florm.row(c["name"], detail, sym, col, _container_buttons(c["name"], running)))
        title = T("Autres conteneurs", "Other containers") if _data["files"] else T("Conteneurs", "Containers")
        if rows or not _data["files"]:
            sections.append(florm.section(title, rows, T("Aucun conteneur", "No container") if _data["items"] is not None and not note_color == "red" else ""))
        # nothing changed since the last time: nothing sent (Florm does not even redraw)
        same = json.dumps([sections, toolbar, note, note_color])
        if same == _screen.get("last") and not show:
            return True
        _screen["last"] = same
    return florm.view(SCREEN, "Docker", sections, toolbar, note, note_color, show=show)


@florm.command("screen")
def screen(ctx):
    root = ctx.root or (os.path.dirname(ctx.file) if ctx.file else None)
    if root != _screen["root"]:
        _screen["root"] = root
        with _lock:
            _data["files"] = []
    _screen["open"] = True
    _draw(show=True)
    _wake.set()
    if _screen["thread"] is None:
        _screen["thread"] = threading.Thread(target=_fetcher, daemon=True)
        _screen["thread"].start()


@florm.on("view_closed")
def closed(ctx):
    if ctx.view == SCREEN:
        _screen["open"] = False
        _screen["last"] = None


def _in_background(key, doing, argv, done):
    """`argv` run on a thread (the screen stays usable), `key` marked « doing » meanwhile."""
    _busy[key] = doing
    _draw()

    def go():
        try:
            docker_lib.run(argv)
            florm.status(done)
        except docker_lib.DockerError as e:
            _fail(e)
        finally:
            _busy.pop(key, None)
            _wake.set()
    threading.Thread(target=go, daemon=True).start()


@florm.action("refresh")
def refresh(ctx, arg):
    _wake.set()


@florm.action("logs")
def logs(ctx, name):
    florm.terminal(f"docker logs -f --tail 200 {name}")


@florm.action("shell")
def shell(ctx, name):
    florm.terminal(docker_lib.shell_line(f"docker exec -it {name}"))


def _container_op(what):
    doing = {"restart": T("redémarrage…", "restarting…"), "stop": T("arrêt…", "stopping…"), "start": T("démarrage…", "starting…")}[what]
    done = {"restart": T("{} redémarré", "{} restarted"), "stop": T("{} arrêté", "{} stopped"), "start": T("{} démarré", "{} started")}[what]

    def op(ctx, name):
        _in_background(name, doing, ["docker", what, name], done.format(name))
    return op


for _what in ("restart", "stop", "start"):
    florm.action(_what)(_container_op(_what))


@florm.action("inspect")
def inspect(ctx, name):
    def go():
        try:
            data = json.loads(docker_lib.run(["docker", "inspect", name]))
        except (docker_lib.DockerError, ValueError) as e:
            _fail(e)
            return
        path = os.path.join(tempfile.gettempdir(), f"docker-inspect-{name}.json")
        with open(path, "w", encoding="utf-8") as f:
            json.dump(data, f, indent=2)
        florm.open(path)
    threading.Thread(target=go, daemon=True).start()


@florm.action("rm")
def rm(ctx, name):
    sure = florm.pick([T(f"Oui, supprimer {name}", f"Yes, remove {name}"), T("Annuler", "Cancel")], T("Supprimer le conteneur ?", "Remove the container?"))
    if sure == 0:
        _in_background(name, T("suppression…", "removing…"), ["docker", "rm", "-f", name], T(f"{name} supprimé", f"{name} removed"))


def _project_of(file):
    with _lock:
        return next((p for f, p in _data["files"] if f == file), None)


def _compose_terminal(file, *args):
    if not os.path.isfile(file):
        _fail(T(f"{file} n'existe plus", f"{file} does not exist any more"))
        return
    florm.terminal(docker_lib.compose_line(docker_lib.compose_argv(), file, *args, project=_project_of(file)))
    _wake.set()


def _split(arg):
    file, _, svc = arg.partition("\t")
    return file, svc


florm.action("c_up")(lambda ctx, file: _compose_terminal(file, "up", "-d"))
florm.action("c_down")(lambda ctx, file: _compose_terminal(file, "down"))
florm.action("c_build")(lambda ctx, file: _compose_terminal(file, "build"))
florm.action("c_pull")(lambda ctx, file: _compose_terminal(file, "pull"))
florm.action("c_logs")(lambda ctx, arg: _compose_terminal(_split(arg)[0], "logs", "-f", "--tail", "200", *([_split(arg)[1]] if _split(arg)[1] else [])))
florm.action("c_open")(lambda ctx, file: florm.open(file))


@florm.action("c_shell")
def c_shell(ctx, arg):
    file, svc = _split(arg)
    florm.terminal(docker_lib.shell_line(docker_lib.compose_line(docker_lib.compose_argv(), file, "exec", svc, project=_project_of(file))))


def _service_op(args, doing, done):
    def op(ctx, arg):
        file, svc = _split(arg)
        argv = [*docker_lib.compose_argv_of(docker_lib.compose_argv(), file, _project_of(file)), *args, *([svc] if svc else [])]
        _in_background(arg, doing, argv, done.format(svc or _short(file)))
    return op


florm.action("c_restart")(_service_op(["restart"], T("redémarrage…", "restarting…"), T("{} redémarré", "{} restarted")))
florm.action("c_restart_all")(_service_op(["restart"], T("redémarrage…", "restarting…"), T("{} redémarré", "{} restarted")))
florm.action("c_stop")(_service_op(["stop"], T("arrêt…", "stopping…"), T("{} arrêté", "{} stopped")))
florm.action("c_start")(_service_op(["up", "-d"], T("démarrage…", "starting…"), T("{} démarré", "{} started")))


@florm.action("c_fg")
def c_fg(ctx, arg):
    """The service in the foreground, with a terminal of its own (`run`: stdin and a tty, which `up`
    does not give): the one started in the background is stopped first, for its ports."""
    file, svc = _split(arg)
    if not os.path.isfile(file):
        _fail(T(f"{file} n'existe plus", f"{file} does not exist any more"))
        return
    line = lambda *a: docker_lib.compose_line(docker_lib.compose_argv(), file, *a, project=_project_of(file))
    florm.terminal(f"{line('stop', svc)} && {line('run', '--rm', '--service-ports', svc)}")
    _wake.set()


@florm.action("c_rm")
def c_rm(ctx, arg):
    file, svc = _split(arg)
    sure = florm.pick([T(f"Oui, supprimer le conteneur de {svc}", f"Yes, remove the container of {svc}"), T("Annuler", "Cancel")], T("Supprimer le conteneur du service ?", "Remove the container of the service?"))
    if sure == 0:
        _service_op(["rm", "--stop", "--force"], T("suppression…", "removing…"), T("{} supprimé", "{} removed"))(ctx, arg)


@florm.action("c_rm_all")
def c_rm_all(ctx, file):
    choice = florm.pick([
        T("Supprimer les conteneurs et le réseau (down)", "Remove the containers and the network (down)"),
        T("Supprimer aussi les volumes (down -v) : leurs données sont perdues", "Remove the volumes too (down -v): their data is lost"),
        T("Annuler", "Cancel"),
    ], T(f"Supprimer {_short(file)} ?", f"Remove {_short(file)}?"))
    if choice == 0:
        _compose_terminal(file, "down", "--remove-orphans")
    elif choice == 1:
        _compose_terminal(file, "down", "--volumes", "--remove-orphans")


@florm.action("c_add")
def c_add(ctx, arg):
    path = florm.input(T("Le fichier compose (ou son dossier)", "The compose file (or its folder)"), _screen["root"] or "")
    if not path:
        return
    path = os.path.abspath(os.path.expanduser(path.strip()))
    file = docker_lib.compose_files_in(path, 0)[0] if os.path.isdir(path) and docker_lib.compose_files_in(path, 0) else path
    if not os.path.isfile(file):
        _fail(T(f"pas de fichier compose : {path}", f"no compose file: {path}"))
        return
    known = _known()
    if file not in known:
        _set_known(known + [file])
    _wake.set()


@florm.action("c_forget")
def c_forget(ctx, file):
    _set_known([f for f in _known() if f != file])
    with _lock:
        _data["files"] = [x for x in _data["files"] if x[0] != file]
    _draw()
    _wake.set()


florm.main()
