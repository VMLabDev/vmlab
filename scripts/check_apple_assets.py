#!/usr/bin/env python3
"""Fail when an Apple file is tracked (PRD §22.9, rules C2 and C3).

1. `git ls-files hv/apple-assets` lists exactly .gitignore, MANIFEST.toml and
   README.md, and git ignores every path the manifest names.
2. No tracked file has an Apple extension or container signature, or the size
   and sha256 of a manifest entry (scripts/apple_assets.py).
3. The manifest is well formed, no workflow caches hv/apple-assets, and the
   manual and PRD §22.9 name the manifest and each of its paths.
4. No workflow and no gate recipe (the justfile and .just/ outside the
   apple-assets module) calls `apple-assets::fetch`, `::verify` or `::link`
   or the script behind them, and that script refuses to run when CI is set.

Usage: check_apple_assets.py [REPO]   (default: the current directory)
"""

from pathlib import Path
import re
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
import apple_assets  # noqa: E402

MANUAL = 'docs/manual/pages/guide/templates.wcl'
PRD = 'docs/vmlab-prd.md'
PRD_SECTION = '### 22.9 '


def git(repo, *args):
    return subprocess.run(['git', '-C', str(repo), *args], check=True,
                          capture_output=True).stdout


def tracked(repo, *paths):
    out = git(repo, 'ls-files', '-z', '--', *paths)
    return [p for p in out.decode('utf-8', 'surrogateescape').split('\0') if p]


def ignored(repo, path):
    return subprocess.run(['git', '-C', str(repo), 'check-ignore', '-q', '--no-index', '--', path],
                          capture_output=True).returncode == 0


def directory_problems(repo, entries):
    problems = []
    listed = sorted(p.removeprefix(apple_assets.ASSET_DIR + '/')
                    for p in tracked(repo, apple_assets.ASSET_DIR))
    if listed != sorted(apple_assets.TRACKED):
        extra = sorted(set(listed) - set(apple_assets.TRACKED))
        missing = sorted(set(apple_assets.TRACKED) - set(listed))
        if extra:
            problems.append(f'{apple_assets.ASSET_DIR}: tracked beyond the three files: '
                            + ', '.join(extra))
        if missing:
            problems.append(f'{apple_assets.ASSET_DIR}: not tracked: ' + ', '.join(missing))
    for entry in entries:
        path = apple_assets.asset_path(entry)
        if not ignored(repo, path):
            problems.append(f'{path}: a manifest path that git does not ignore')
    return problems


def file_problems(repo, entries):
    problems = []
    for path in tracked(repo):
        full = Path(repo, path)
        why = apple_assets.name_refusal(path)
        if not why and full.is_file() and not full.is_symlink():
            why = apple_assets.file_refusal(full, entries, name=path)
        if why:
            problems.append(f'{path}: {why}')
    return problems


def cache_paths(text):
    """The `path:` values of a workflow file, inline or as a block."""
    paths = []
    lines = text.splitlines()
    for index, line in enumerate(lines):
        match = re.match(r'^(\s*)path:\s*(.*)$', line)
        if not match:
            continue
        value = match.group(2).strip()
        if value in ('|', '>', '|-', '>-'):
            indent = len(match.group(1))
            for follow in lines[index + 1:]:
                if follow.strip() and len(follow) - len(follow.lstrip()) <= indent:
                    break
                if follow.strip():
                    paths.append(follow.strip())
        elif value:
            paths.append(value.strip('\'"'))
    return paths


def covers_assets(path):
    path = path.strip().lstrip('!')
    path = path.removeprefix('${{ github.workspace }}/').removeprefix('./')
    if 'apple-assets' in path:
        return True
    target = apple_assets.ASSET_DIR
    path = path.rstrip('/')
    return path in ('', '.', '*', '**', 'hv', 'hv/*', 'hv/**') or target.startswith(path + '/')


def workflow_problems(repo):
    """Keep the C2 cache guard if a workflow is added again."""
    problems = []
    for workflow in sorted(Path(repo, '.github/workflows').glob('*.y*ml')):
        text = workflow.read_text()
        if 'apple-assets' in text:
            problems.append(f'{workflow.relative_to(repo)}: names {apple_assets.ASSET_DIR}')
            continue
        for path in cache_paths(text):
            if covers_assets(path):
                problems.append(f'{workflow.relative_to(repo)}: path {path!r} covers '
                                f'{apple_assets.ASSET_DIR}')
    return problems


FETCH_SCRIPT = 'scripts/apple_assets_fetch.py'
FETCH_MODULE = '.just/apple-assets/'
GATE_CALLS = ('apple-assets::', 'apple_assets_fetch')


def gate_problems(repo):
    """Rule C2 for the fetch recipes: no workflow or gate recipe calls them,
    and the script refuses under CI."""
    problems = []
    for path in tracked(repo, '.github', '.just', 'justfile'):
        if path.startswith(FETCH_MODULE):
            continue
        try:
            text = Path(repo, path).read_text()
        except (OSError, UnicodeDecodeError):
            continue
        for call in GATE_CALLS:
            if call in text:
                problems.append(f'{path}: calls {call} (the Apple file fetch runs on the '
                                'user\'s machine, never in CI or a gate)')
                break
    script = Path(repo, FETCH_SCRIPT)
    if script.is_file() and "os.environ.get('CI')" not in script.read_text():
        problems.append(f'{FETCH_SCRIPT}: does not refuse to run when CI is set')
    return problems


def prd_section(text):
    start = text.find(PRD_SECTION)
    if start < 0:
        return ''
    end = text.find('\n### ', start + 1)
    return text[start:] if end < 0 else text[start:end]


def doc_problems(repo, entries):
    problems = []
    docs = {MANUAL: Path(repo, MANUAL), f'{PRD} §22.9': Path(repo, PRD)}
    for label, path in docs.items():
        try:
            text = path.read_text()
        except OSError:
            problems.append(f'{label}: missing')
            continue
        if label != MANUAL:
            text = prd_section(text)
        wanted = [f'{apple_assets.ASSET_DIR}/MANIFEST.toml']
        wanted += [apple_assets.asset_path(entry) for entry in entries]
        for name in wanted:
            if name not in text:
                problems.append(f'{label}: does not name {name}')
    return problems


def problems(repo):
    try:
        entries = apple_assets.load_manifest(Path(repo, apple_assets.ASSET_DIR, 'MANIFEST.toml'))
    except ValueError as error:
        return [str(error)]
    return (directory_problems(repo, entries) + file_problems(repo, entries)
            + workflow_problems(repo) + gate_problems(repo) + doc_problems(repo, entries))


def main(argv):
    repo = argv[1] if len(argv) > 1 else '.'
    found = problems(repo)
    for line in found:
        print(f'check_apple_assets: {line}', file=sys.stderr)
    if found:
        print(f'check_apple_assets: {len(found)} problem(s); no Apple file may be tracked '
              f'(see {apple_assets.ASSET_DIR}/README.md)', file=sys.stderr)
        return 1
    return 0


if __name__ == '__main__':
    sys.exit(main(sys.argv))
