"""The Docker extension of Florm: the containers and the compose file of the project, from the
palette (extension.toml); what lasts or shows something (logs, up, a shell) in Florm's terminal."""

import json
import os
import tempfile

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


florm.main()
