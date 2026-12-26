"""Install maintained demo source and the shared website theme."""
import shutil
from pathlib import Path


def install_runtime(root: Path, destination: Path, source: str, files: tuple[str, ...]) -> None:
    for name in files:
        shutil.copyfile(root / source / name, destination / name)
    for name in ('theme.css', 'theme.js'):
        shutil.copyfile(root / 'website/static' / name, destination / name)
