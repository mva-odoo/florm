#!/usr/bin/env bash
# Publie une nouvelle version de Florm, d'un coup : récupère les commits des autres sessions, pousse,
# lance la release au numéro suivant la plus haute version publiée, et suit sa compilation.
#
# Usage : scripts/release.sh            -> version mineure suivante (1.102.0 -> 1.103.0)
#         scripts/release.sh --patch    -> correctif (1.102.0 -> 1.102.1)
#         scripts/release.sh 1.110.0    -> ce numéro-là
#         scripts/release.sh --yes      -> sans demander confirmation (combinable)
#
# Il faut git et gh (connecté : gh auth login). Le numéro vient de la plus HAUTE version publiée sur
# GitHub, pas de la plus récente : une release au numéro trop bas ne serait jamais proposée en mise à
# jour (et deviendrait « Latest » sur GitHub par sa date).
set -euo pipefail

cd "$(dirname "$0")/.."

bump=minor
wanted=""
yes=0
for arg in "$@"; do
    case "$arg" in
        --patch) bump=patch ;;
        --minor) bump=minor ;;
        --yes|-y) yes=1 ;;
        -h|--help) sed -n '2,12p' "$0"; exit 0 ;;
        [0-9]*.[0-9]*.[0-9]*) wanted="$arg" ;;
        *) echo "Argument inconnu : $arg (voir --help)" >&2; exit 2 ;;
    esac
done

say() { printf '\033[1m%s\033[0m\n' "$*"; }

# 1. rien de non commité (la release se fait depuis ce qui est sur GitHub)
if [ -n "$(git status --porcelain)" ]; then
    echo "Des modifications ne sont pas commitées :" >&2
    git status --short >&2
    exit 1
fi
branch=$(git rev-parse --abbrev-ref HEAD)
if [ "$branch" != "main" ]; then
    echo "Tu es sur la branche « $branch » : les releases se font depuis main." >&2
    exit 1
fi

# 2. les commits des autres sessions, les nôtres replacés par-dessus
say "→ Récupération de origin/main…"
git pull --rebase origin main

# 3. le numéro : la plus haute version publiée, augmentée
latest=$(gh release list --limit 100 --exclude-drafts --json tagName -q '.[].tagName' \
    | sed 's/^v//' | grep -E '^[0-9]+\.[0-9]+\.[0-9]+$' | sort -t. -k1,1n -k2,2n -k3,3n | tail -1)
latest=${latest:-0.0.0}
IFS=. read -r major minor patch <<< "$latest"
if [ -n "$wanted" ]; then
    version=$wanted
elif [ "$bump" = patch ]; then
    version="$major.$minor.$((patch + 1))"
else
    version="$major.$((minor + 1)).0"
fi
newest=$(printf '%s\n%s\n' "$latest" "$version" | sort -t. -k1,1n -k2,2n -k3,3n | tail -1)
if [ "$newest" != "$version" ] || [ "$version" = "$latest" ]; then
    echo "La version $version n'est pas au-dessus de la plus haute publiée ($latest)." >&2
    exit 1
fi

say "Plus haute version publiée : $latest"
say "Nouvelle version         : $version"
# what is new since the last release (its tag fetched), not only what is still to push
git fetch -q origin "refs/tags/v$latest:refs/tags/v$latest" 2>/dev/null || true
if git rev-parse -q --verify "refs/tags/v$latest" >/dev/null; then
    echo "Nouveau depuis la $latest :"
    git log --oneline "v$latest..HEAD" | sed 's/^/  /'
    [ -z "$(git log --oneline "v$latest..HEAD")" ] && echo "  (rien : ce serait la même chose que la $latest)"
else
    echo "Commits pas encore poussés :"
    git log --oneline "origin/main..HEAD" | sed 's/^/  /'
fi
unpushed=$(git log --oneline origin/main..HEAD | wc -l)
[ "$unpushed" -gt 0 ] && echo "(dont $unpushed à pousser)"
if [ "$yes" != 1 ]; then
    read -r -p "Pousser et publier la $version ? [o/N] " answer
    case "$answer" in o|O|oui|y|Y|yes) ;; *) echo "Annulé."; exit 1 ;; esac
fi

# 4. pousser, publier, suivre
say "→ Push…"
git push origin main
say "→ Release ${version}…"
gh workflow run release.yml -f version="$version"
sleep 5
run=$(gh run list --workflow release.yml --limit 1 --json databaseId -q '.[0].databaseId')
say "→ Compilation sur GitHub (Linux, Windows, macOS, Arch) : https://github.com/$(gh repo view --json nameWithOwner -q .nameWithOwner)/actions/runs/$run"
# une erreur passagère de GitHub (502…) coupe le suivi, pas la compilation : on le reprend
until gh run watch "$run" --exit-status --compact; do
    state=$(gh run view "$run" --json status,conclusion -q '.status + " " + .conclusion' 2>/dev/null || echo "?")
    case "$state" in
        "completed success") break ;;
        completed*)
            echo "✗ La release $version a échoué : gh run view $run --log-failed" >&2
            exit 1 ;;
    esac
    say "… suivi interrompu ($state), reprise dans 10 s"
    sleep 10
done
say "✓ Florm $version est publiée."
