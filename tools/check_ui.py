"""Open the actual Tauri release binary and await a successful UI handshake."""
import os
from pathlib import Path
import subprocess
import sys

binary = Path(sys.argv[1]) if len(sys.argv) > 1 else Path(
    'desktop/target/release/rescue-desktop' + ('.exe' if sys.platform == 'win32' else '')
)
command = [str(binary.resolve()), '--check-ui']
if sys.platform.startswith('linux'):
    os.environ['WEBKIT_DISABLE_DMABUF_RENDERER'] = '1'
    os.environ['LIBGL_ALWAYS_SOFTWARE'] = '1'
    command = ['xvfb-run', '-a', 'dbus-run-session', '--', *command]
result = subprocess.run(command, timeout=90)
if result.returncode != 42:
    raise SystemExit(f'Expected webview readiness signal, got exit {result.returncode}')
print('Desktop loaded the bundled UI and both native format catalogs.')
