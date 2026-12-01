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

SCREEN = "docker"
REFRESH = 3  # seconds between two refreshes of the open screen
_screen = {"root": None, "open": False, "thread": None}
_busy = {}  # container or service → what is being done to it ("stopping…")
_draw_lock = threading.Lock()


def _compose_of_project():
    root = _screen["root"]
    return docker_lib.compose_file(root, root) if root else None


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
        florm.button("✕", "rm", name, T("Supprimer…", "Remove…"), "red"),
    ]
    return b


def _row_state(key, state):
    """(symbol, color) of a row, « … » while something is done to it."""
    if key in _busy:
        return "…", "yellow"
    return docker_lib.symbol(state), docker_lib.color(state)


def _draw(show=False):
    """The screen built from what Docker says now, and sent. False when its tab is closed."""
    with _draw_lock:
        toolbar = [florm.button(T("⟳ Rafraîchir", "⟳ Refresh"), "refresh", tip=T(f"Rafraîchi tout seul toutes les {REFRESH} s", f"Refreshed by itself every {REFRESH} s"))]
        sections, note, note_color = [], "", ""
        try:
            items = docker_lib.containers()
        except docker_lib.DockerError as e:
            items, note, note_color = [], T("Docker ne répond pas : ", "Docker does not answer: ") + str(e), "red"
        file = _compose_of_project()
        rest = items
        if file:
            rel = os.path.relpath(file, _screen["root"])
            mine = [c for c in items if docker_lib.of_compose(c, file)]
            rest = [c for c in items if c not in mine]
            try:
                names = docker_lib.services(file)
            except docker_lib.DockerError as e:
                names = sorted({c["service"] for c in mine if c["service"]})
                note = note or T("compose : ", "compose: ") + str(e)
                note_color = note_color or "yellow"
            rows = []
            for svc in names + sorted({c["service"] for c in mine} - set(names) - {""}):
                c = next((c for c in mine if c["service"] == svc), None)
                state = c["state"] if c else ""
                running = state in ("running", "restarting", "paused")
                sym, col = _row_state("svc:" + svc, state)
                detail = " · ".join(x for x in (c["name"], c["status"], c["ports"]) if x) if c else T("pas créé", "not created")
                if "svc:" + svc in _busy:
                    detail = _busy["svc:" + svc] + " · " + detail
                b = [florm.button("Logs", "c_logs", svc, T("Logs du service (suivis)", "Logs of the service (followed)"))]
                if running:
                    b += [
                        florm.button("Shell", "c_shell", svc, T("Un shell dans le service", "A shell in the service")),
                        florm.button("⟳", "c_restart", svc, T("Redémarrer le service", "Restart the service")),
                        florm.button("■", "c_stop", svc, T("Arrêter le service", "Stop the service")),
                    ]
                else:
                    b.append(florm.button("▶", "c_start", svc, T("Démarrer le service (up -d)", "Start the service (up -d)"), "green"))
                rows.append(florm.row(svc, detail, sym, col, b))
            sections.append(florm.section(
                "compose · " + rel,
                rows,
                T("Aucun service dans le fichier", "No service in the file"),
                [
                    florm.button("▶ up -d", "c_up", tip=T("Démarrer tous les services (dans le terminal)", "Start every service (in the terminal)")),
                    florm.button("■ down", "c_down", tip=T("Arrêter et retirer les services (dans le terminal)", "Stop and remove the services (in the terminal)")),
                    florm.button("build", "c_build", tip=T("Construire les images (dans le terminal)", "Build the images (in the terminal)")),
                    florm.button("pull", "c_pull", tip=T("Mettre à jour les images (dans le terminal)", "Update the images (in the terminal)")),
                    florm.button("Logs", "c_logs", tip=T("Logs de tous les services (suivis)", "Logs of every service (followed)")),
                ],
            ))
        rows = []
        for c in rest:
            running = c["state"] in ("running", "restarting", "paused")
            sym, col = _row_state(c["name"], c["state"])
            where = f"{c['project']} › {c['service']}" if c["project"] and c["service"] else ""
            detail = " · ".join(x for x in (_busy.get(c["name"], ""), where, c["image"], c["status"], c["ports"]) if x)
            rows.append(florm.row(c["name"], detail, sym, col, _container_buttons(c["name"], running)))
        title = T("Autres conteneurs", "Other containers") if file else T("Conteneurs", "Containers")
        sections.append(florm.section(title, rows, T("Aucun conteneur", "No container") if not note_color == "red" else ""))
        # nothing changed since the last time: nothing sent (Florm does not even redraw)
        same = json.dumps([sections, toolbar, note, note_color])
        if same == _screen.get("last") and not show:
            return True
        _screen["last"] = same
        return florm.view(SCREEN, "Docker", sections, toolbar, note, note_color, show=show)


def _refresher():
    while True:
        time.sleep(REFRESH)
        if _screen["open"]:
            try:
                _screen["open"] = _draw()
            except Exception as e:  # Florm gone, or Docker in a strange state: tried again later
                print(f"refresh: {e}")


@florm.command("screen")
def screen(ctx):
    _screen["root"] = ctx.root or (os.path.dirname(ctx.file) if ctx.file else None)
    _screen["open"] = True
    _draw(show=True)
    if _screen["thread"] is None:
        _screen["thread"] = threading.Thread(target=_refresher, daemon=True)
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
            _draw()
    threading.Thread(target=go, daemon=True).start()


@florm.action("refresh")
def refresh(ctx, arg):
    _draw()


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
    try:
        data = json.loads(docker_lib.run(["docker", "inspect", name]))
    except (docker_lib.DockerError, ValueError) as e:
        _fail(e)
        return
    path = os.path.join(tempfile.gettempdir(), f"docker-inspect-{name}.json")
    with open(path, "w", encoding="utf-8") as f:
        json.dump(data, f, indent=2)
    florm.open(path)


@florm.action("rm")
def rm(ctx, name):
    sure = florm.pick([T(f"Oui, supprimer {name}", f"Yes, remove {name}"), T("Annuler", "Cancel")], T("Supprimer le conteneur ?", "Remove the container?"))
    if sure == 0:
        _in_background(name, T("suppression…", "removing…"), ["docker", "rm", "-f", name], T(f"{name} supprimé", f"{name} removed"))


def _compose():
    file = _compose_of_project()
    if not file:
        raise docker_lib.DockerError(T("plus de fichier compose dans le projet", "no compose file in the project any more"))
    return file, docker_lib.compose_argv()


def _compose_terminal(*args):
    try:
        file, base = _compose()
    except docker_lib.DockerError as e:
        _fail(e)
        return
    florm.terminal(docker_lib.compose_line(base, file, *args))


florm.action("c_up")(lambda ctx, arg: _compose_terminal("up", "-d"))
florm.action("c_down")(lambda ctx, arg: _compose_terminal("down"))
florm.action("c_build")(lambda ctx, arg: _compose_terminal("build"))
florm.action("c_pull")(lambda ctx, arg: _compose_terminal("pull"))
florm.action("c_logs")(lambda ctx, svc: _compose_terminal("logs", "-f", "--tail", "200", *([svc] if svc else [])))


@florm.action("c_shell")
def c_shell(ctx, svc):
    try:
        file, base = _compose()
    except docker_lib.DockerError as e:
        _fail(e)
        return
    florm.terminal(docker_lib.shell_line(docker_lib.compose_line(base, file, "exec", svc)))


def _service_op(args, doing, done):
    def op(ctx, svc):
        try:
            file, base = _compose()
        except docker_lib.DockerError as e:
            _fail(e)
            return
        _in_background("svc:" + svc, doing, [*base, "-f", file, *args, svc], done.format(svc))
    return op


florm.action("c_restart")(_service_op(["restart"], T("redémarrage…", "restarting…"), T("{} redémarré", "{} restarted")))
florm.action("c_stop")(_service_op(["stop"], T("arrêt…", "stopping…"), T("{} arrêté", "{} stopped")))
florm.action("c_start")(_service_op(["up", "-d"], T("démarrage…", "starting…"), T("{} démarré", "{} started")))


florm.main()
