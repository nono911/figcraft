"""Create a self-contained React + Vite workspace for FigCraft’s live designer."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess


DEPENDENCIES = {"react": "18.3.1", "react-dom": "18.3.1"}
DEV_DEPENDENCIES = {
    "@types/react": "18.3.31",
    "@types/react-dom": "18.3.7",
    "typescript": "5.9.3",
    "vite": "5.4.21",
}
PACKAGE = {
    "name": "figcraft-design",
    "version": "1.0.0",
    "private": True,
    "type": "module",
    "scripts": {
        "dev": "vite --host 127.0.0.1",
        "typecheck": "tsc --noEmit",
        "build": "vite build",
    },
    "dependencies": DEPENDENCIES,
    "devDependencies": DEV_DEPENDENCIES,
}
TSCONFIG = {
    "compilerOptions": {
        "target": "ES2022",
        "lib": ["ES2022", "DOM", "DOM.Iterable"],
        "module": "ESNext",
        "moduleResolution": "Bundler",
        "jsx": "react-jsx",
        "strict": True,
        "skipLibCheck": True,
        "noEmit": True,
    },
    "include": ["src"],
}
INDEX = """<!doctype html>
<html lang="en">
  <head>
    <meta charset="UTF-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1.0" />
    <title>FigCraft Design</title>
  </head>
  <body>
    <div id="root"></div>
    <script type="module" src="/src/main.tsx"></script>
  </body>
</html>
"""
MAIN = """import { createRoot } from 'react-dom/client';
import App from './App';
import './style.css';

createRoot(document.getElementById('root')!).render(<App />);
"""
APP = """export default function App() {
  return (
    <main>
      <h1>Design workspace</h1>
    </main>
  );
}
"""
STYLE = """* { box-sizing: border-box; }
body { margin: 0; font-family: system-ui, sans-serif; }
main { padding: 24px; }
"""


def write_json(path, value):
    path.write_text(json.dumps(value, indent=2) + "\n", encoding="utf-8")


def validate_dependencies(source):
    if source.is_symlink() or not source.is_dir():
        raise ValueError("Choose an installed, self-contained node_modules directory")
    source = source.resolve(strict=True)
    for name, version in {**DEPENDENCIES, **DEV_DEPENDENCIES}.items():
        try:
            info = json.loads((source / name / "package.json").read_text(encoding="utf-8"))
        except (OSError, ValueError) as error:
            raise ValueError(f"Missing installed package {name}@{version}") from error
        if info.get("version") != version:
            raise ValueError(f"Expected installed package {name}@{version}")
    for name in ("vite/bin/vite.js", "typescript/lib/typescript.js"):
        if not (source / name).is_file():
            raise ValueError(f"Missing installed dependency entry point: {name}")
    # Preserve only links that continue to resolve inside the copied tree.
    for base, dirs, files in os.walk(source):
        for name in (*dirs, *files):
            path = Path(base) / name
            if path.is_symlink():
                if path.readlink().is_absolute() or not path.resolve(strict=True).is_relative_to(source):
                    raise ValueError(f"Dependency link leaves node_modules: {path.relative_to(source)}")


def reuse_dependencies(source, destination):
    source = Path(source).expanduser().absolute()
    validate_dependencies(source)
    shutil.copytree(source, destination / "node_modules", symlinks=True)
    # A matching npm lock describes the reused packages and supports future npm ci.
    lock_path = source.parent / "package-lock.json"
    if lock_path.is_file() and not lock_path.is_symlink():
        lock = json.loads(lock_path.read_text(encoding="utf-8"))
        root = lock.get("packages", {}).get("")
        if root and all(root.get(key) == PACKAGE[key] for key in ("dependencies", "devDependencies")):
            for info in (lock, root):
                info.update(name=PACKAGE["name"], version=PACKAGE["version"])
            write_json(destination / "package-lock.json", lock)


def scaffold(output, node_modules=None):
    """Create a new workspace, reusing installed dependencies or the offline npm cache."""
    output = Path(output).expanduser().absolute()
    if node_modules is not None:
        node_modules = Path(node_modules).expanduser().absolute()
    # Never overwrite a pre-existing workspace, even if the directory is empty.
    output.mkdir()
    try:
        src = output / "src"
        src.mkdir()
        write_json(output / "package.json", PACKAGE)
        write_json(output / "tsconfig.json", TSCONFIG)
        (output / "index.html").write_text(INDEX, encoding="utf-8")
        (src / "main.tsx").write_text(MAIN, encoding="utf-8")
        (src / "App.tsx").write_text(APP, encoding="utf-8")
        (src / "style.css").write_text(STYLE, encoding="utf-8")
        if node_modules is not None:
            reuse_dependencies(node_modules, output)
        else:
            subprocess.run(
                ["npm", "install", "--offline", "--ignore-scripts", "--no-audit", "--no-fund"],
                cwd=output, check=True,
            )
            validate_dependencies(output / "node_modules")
    except Exception:
        shutil.rmtree(output)
        raise
    return output


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output_directory", type=Path, help="New directory with an existing parent")
    parser.add_argument("--node-modules", type=Path, default=os.environ.get("FIGCRAFT_REACT_NODE_MODULES"),
                        help="Reuse installed matching packages instead of the offline npm cache")
    args = parser.parse_args()
    try:
        path = scaffold(args.output_directory, args.node_modules)
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"Unable to create design workspace: {error}\n")
    print(path)


if __name__ == "__main__":
    main()
