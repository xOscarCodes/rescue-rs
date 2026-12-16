"""Collect dependency license text for inclusion with the native kits."""
from pathlib import Path
import hashlib
import json
import shutil
import subprocess

dest = Path('ThirdParty')
dest.mkdir(exist_ok=True)
host = next(line.split()[1] for line in subprocess.check_output(
    ['rustc', '-vV'], text=True).splitlines() if line.startswith('host:'))
packages = {}
for manifest in ['Cargo.toml', 'desktop/Cargo.toml']:
    metadata = json.loads(subprocess.check_output([
        'cargo', 'metadata', '--format-version', '1', '--locked', '--manifest-path',
        manifest, '--filter-platform', host]))
    for p in metadata['packages']:
        if p['source']:
            packages[p['id']] = p
index = ['Rescue dependencies for ' + host, 'Includes transitive and build dependencies.', '']
for key in sorted(packages):
    pkg = packages[key]
    path = Path(pkg['manifest_path']).parent
    name, version = pkg['name'], pkg['version']
    index.extend([f"{name} {version}    {pkg['license']}", f'https://crates.io/crates/{name}/{version}'])
    if pkg.get('repository'):
        index.append(pkg['repository'])
    for file in sorted(path.iterdir()):
        if file.is_file() and file.name.lower().startswith(('license', 'notice', 'copyright', 'copying', 'unlicense')):
            data = file.read_bytes()
            code = hashlib.sha256(data).hexdigest()[:24] + '.txt'
            (dest / code).write_bytes(data)
            index.append(f'  {file.name}   {code}')
    index.append('')
api = Path('desktop/node_modules/@tauri-apps/api')
index.append('@tauri-apps/api ' + json.loads((api / 'package.json').read_bytes())['version'])
for file in api.glob('LICENSE*'):
    shutil.copyfile(file, dest / ('tauri-js-' + file.name))
if host.endswith('windows-msvc'):
    for file in Path('docs/webview2').glob('*.txt'):
        shutil.copyfile(file, dest / file.name)
(dest / 'INDEX.txt').write_text('\n'.join(index) + '\n', encoding='utf-8')
