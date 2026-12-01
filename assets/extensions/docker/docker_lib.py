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
    out = run(["docker", "ps", "-a", "--format", "{{json .}}"])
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


SKIPPED = {"node_modules", "__pycache__", "venv", ".venv", "target", "dist", "build"}


def compose_files_in(root, depth=2):
    """The compose files of folder `root` and of its subfolders, `depth` levels down (not in the
    hidden folders nor in node_modules…), the nearest first."""
    found = []
    level = [os.path.abspath(root)] if root and os.path.isdir(root) else []
    for _ in range(depth + 1):
        nxt = []
        for d in level:
            for name in COMPOSE_FILES:
                p = os.path.join(d, name)
                if os.path.isfile(p):
                    found.append(p)
                    break
            try:
                subs = sorted(os.scandir(d), key=lambda e: e.name)
            except OSError:
                continue
            nxt += [e.path for e in subs if e.is_dir(follow_symlinks=False) and not e.name.startswith(".") and e.name not in SKIPPED]
        level = nxt
    return found


def compose_projects(items, exists=os.path.isfile):
    """The compose files the containers come from (their labels, when the file is still there):
    file → project name, in the order of the containers."""
    out = {}
    for c in items:
        for f in c["config_files"][:1]:
            if c["project"] and f not in out and exists(f):
                out[f] = c["project"]
    return out


def compose_argv(which=shutil.which):
    """`docker compose` (the plugin), else the old `docker-compose`."""
    if which("docker-compose") and not which("docker"):
        return ["docker-compose"]
    return ["docker", "compose"]


def compose_argv_of(base, file, project=None):
    """The argv of compose on `file` (its folder as project folder), with the project name of its
    containers when they have one (started with -p, it is not the folder's)."""
    return [*base, *(["-p", project] if project and project != project_name(file) else []), "-f", file]


def compose_line(base, file, *args, project=None):
    """The command line of compose on `file` (quoted for a shell)."""
    return " ".join(shlex.quote(a) if i >= len(base) else a for i, a in enumerate([*compose_argv_of(base, file, project), *args]))


def services(file, base=None, run=run):
    """The services of the compose file `file`."""
    base = base or compose_argv()
    out = run([*base, "-f", file, "config", "--services"])
    return [s.strip() for s in out.splitlines() if s.strip()]


def shell_line(prefix):
    """The shell of a container (`prefix`: `docker exec -it NAME`, `docker compose … exec SERVICE`):
    bash if it has it, else sh."""
    return f"{prefix} sh -c 'command -v bash >/dev/null && exec bash || exec sh'"
