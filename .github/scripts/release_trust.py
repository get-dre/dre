#!/usr/bin/env python3
"""Fail closed unless a release source passed master CI and its archive is attested.

A core patch tag (v0.13.5) may also come from its release branch (release/0.13), cut from the
last stable tag once master holds the next minor. CI runs there by hand
(`gh workflow run ci.yml --ref release/0.13`): a push trigger on release branches would make
ci.yml look like a release workflow to zizmor's cache-poisoning audit.
"""
import functools
import hashlib
import json
import re
from pathlib import Path
import subprocess
import sys
import tempfile
from urllib.parse import quote


def api(path):
    return json.loads(subprocess.run(['gh', 'api', path], check=True, capture_output=True, text=True).stdout)


def branches(tag):
    """master, plus release/X.Y for a core tag vX.Y.Z."""
    m = re.fullmatch(r'v(\d+\.\d+)\.\d+(?:-[0-9A-Za-z.-]+)?', tag or '')
    return ('master', f'release/{m[1]}') if m else ('master',)


@functools.lru_cache(maxsize=None)
def release_commit(repo, ref, tag=None):
    sha = api(f'repos/{repo}/commits/{quote(ref, safe="")}')['sha']
    runs = api(f'repos/{repo}/actions/workflows/ci.yml/runs?head_sha={sha}&per_page=100')['workflow_runs']
    for branch in branches(tag or ref):
        comparison = api(f'repos/{repo}/compare/{sha}...{branch}')
        if comparison['status'] in ('ahead', 'identical') and any(
                r['head_sha'] == sha and r['head_branch'] == branch and r['conclusion'] == 'success'
                and r['event'] == ('push' if branch == 'master' else 'workflow_dispatch') for r in runs):
            return sha
    raise ValueError(f'{ref}: commit {sha} has no successful CI on {" or ".join(branches(tag or ref))}')


def verify_archive(repo, tag, name, body, checksum):
    if hashlib.sha256(body).hexdigest() != checksum:
        raise ValueError(f'{tag}/{name}: checksum mismatch')
    sha = release_commit(repo, tag)
    with tempfile.TemporaryDirectory(prefix='dre-attestation-') as temporary:
        archive = Path(temporary) / 'archive'
        archive.write_bytes(body)
        subprocess.run(['gh', 'attestation', 'verify', str(archive), '--repo', repo,
                        '--signer-workflow', f'{repo}/.github/workflows/release.yml',
                        '--source-ref', f'refs/tags/{tag}', '--source-digest', sha],
                       check=True, stdout=sys.stderr)


if __name__ == '__main__':
    print(release_commit(*sys.argv[1:]))
