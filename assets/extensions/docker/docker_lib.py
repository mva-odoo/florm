"""What the Docker extension knows of Docker, without Florm: the containers, the compose file of a
project, its services, the command lines. Each function that asks Docker takes `run` (a function
running an argv and giving its standard output), so that it can be tried without Docker."""

import json
import os
import shlex
import shutil
import subprocess

COMPOSE_FILES = ("compose.yaml", "compose.yml", "docker-compose.yaml", "docker-compose.yml")


class DockerError(Exception):
    pass


def run(argv):
    """`argv` run, its standard output; DockerError with what it said when it fails."""
    try:
        p = subprocess.run(argv, capture_output=True, text=True, timeout=60)
    except FileNotFoundError:
        raise DockerError(f"{argv[0]} est introuvable (Docker n'est pas installé ?)")
    except subprocess.TimeoutExpired:
        raise DockerError(f"{' '.join(argv)} : pas de réponse en 60 s")
    if p.returncode != 0:
        raise DockerError((p.stderr or p.stdout).strip().splitlines()[-1] if (p.stderr or p.stdout).strip() else f"code {p.returncode}")
    return p.stdout


def containers(run=run):
    """Every container (running or not): dicts with name, image, state, status, ports, project and
    service (of compose, empty otherwise), the running ones first."""
    out = run(["docker", "ps", "-a", "--no-trunc", "--format", "{{json .}}"])
    items = []
    for line in out.splitlines():
        line = line.strip()
        if not line:
            continue
        try:
            c = json.loads(line)
        except ValueError:
            continue
        labels = parse_labels(c.get("Labels") or "")
        items.append({
            "name": c.get("Names", "").split(",")[0],
            "image": c.get("Image", ""),
            "state": (c.get("State") or "").lower(),
            "status": c.get("Status", ""),
            "ports": c.get("Ports", ""),
            "project": labels.get("com.docker.compose.project", ""),
            "service": labels.get("com.docker.compose.service", ""),
            "config_files": [f for f in labels.get("com.docker.compose.project.config_files", "").split(",") if f],
        })
    order = {"running": 0, "restarting": 1, "paused": 2}
    items.sort(key=lambda c: (order.get(c["state"], 3), c["project"], c["name"]))
    return items


def parse_labels(text):
    """The labels of `docker ps` ("a=1,b=x,y"): a piece without "=" belongs to the value before it
    (the config files of compose are separated by commas too)."""
    labels, last = {}, None
    for piece in text.split(","):
        if "=" in piece:
            last, _, v = piece.partition("=")
            labels[last] = v
        elif last is not None:
            labels[last] += "," + piece
    return labels


def project_name(file):
    """The default project name compose gives the folder of `file`."""
    name = os.path.basename(os.path.dirname(os.path.abspath(file))).lower()
    return "".join(ch for ch in name if ch.isalnum() or ch in "-_")


def of_compose(c, file):
    """Container `c` belongs to the compose file `file`."""
    if c["config_files"]:
        return any(os.path.abspath(f) == os.path.abspath(file) for f in c["config_files"])
    return bool(c["project"]) and c["project"] == project_name(file)


def color(state):
    """The color of a state on the screen."""
    return {"running": "green", "paused": "yellow", "restarting": "yellow", "dead": "red"}.get(state, "gray")


def symbol(state):
    """● running, ‖ paused, ↻ restarting, ○ stopped."""
    return {"running": "●", "paused": "‖", "restarting": "↻"}.get(state, "○")


def label(c):
    """(the line of a container in a list, its detail)."""
    where = f"{c['project']} › {c['service']}" if c["project"] and c["service"] else c["image"]
    detail = " · ".join(x for x in (c["image"] if c["project"] else "", c["status"], c["ports"]) if x)
    return f"{symbol(c['state'])} {c['name']}   {where}", detail


def compose_file(start, root=None):
    """The compose file of `start` (a file or a folder): the nearest one going up, not above
    `root` (the project) when given."""
    if not start:
        return None
    d = os.path.abspath(start if os.path.isdir(start) else os.path.dirname(start))
    stop = os.path.abspath(root) if root else None
    while True:
        for name in COMPOSE_FILES:
            p = os.path.join(d, name)
            if os.path.isfile(p):
                return p
        if d == stop:
            return None
        parent = os.path.dirname(d)
        if parent == d:
            return None
        d = parent


def compose_argv(which=shutil.which):
    """`docker compose` (the plugin), else the old `docker-compose`."""
    if which("docker-compose") and not which("docker"):
        return ["docker-compose"]
    return ["docker", "compose"]


def compose_line(base, file, *args):
    """The command line of compose on `file` (quoted for a shell), its folder as project folder."""
    return " ".join([*base, "-f", shlex.quote(file), *args])


def services(file, base=None, run=run):
    """The services of the compose file `file`."""
    base = base or compose_argv()
    out = run([*base, "-f", file, "config", "--services"])
    return [s.strip() for s in out.splitlines() if s.strip()]


def shell_line(prefix):
    """The shell of a container (`prefix`: `docker exec -it NAME`, `docker compose … exec SERVICE`):
    bash if it has it, else sh."""
    return f"{prefix} sh -c 'command -v bash >/dev/null && exec bash || exec sh'"
