"""Install one compiled wearable browser fixture for both guides."""
import hashlib
import shutil
from pathlib import Path

if __package__:
    from .demo_assets import install_runtime
else:
    from demo_assets import install_runtime

GUIDES = {
    'website/guide/smartwatch.md': 'watch',
    'website/guide/voice-wearable.md': 'voice',
}
ROUTE = 'demos/wearable/'
SOURCE = 'tests/browser/wearable-demo'
WASM = 'target/wasm32-unknown-unknown/release/nxrs_wearable_browser.wasm'


def install(root: Path, output: Path, artifact: Path | None = None) -> dict:
    artifact = artifact or root / WASM
    if not artifact.is_file():
        raise ValueError('Build the wearable browser fixture: cargo build --locked -p nxrs-wearable-browser --target wasm32-unknown-unknown --release')
    data = artifact.read_bytes()
    if not data.startswith(b'\x00asm\x01\x00\x00\x00') or len(data) > 2 * 1024 * 1024:
        raise ValueError('Invalid wearable WebAssembly artifact')
    destination = output / ROUTE
    destination.mkdir(parents=True, exist_ok=True)
    install_runtime(root, destination, SOURCE, ('index.html', 'style.css', 'app.mjs', 'microphone.mjs', 'microphone-worklet.mjs'))
    (destination / 'wearable.wasm').write_bytes(data)
    shutil.copyfile(root / 'service/ui/fonts/OFL.txt', destination / 'Inter-LICENSE.txt')
    return {'wasm_sha256': hashlib.sha256(data).hexdigest(), 'wasm_bytes': len(data)}
