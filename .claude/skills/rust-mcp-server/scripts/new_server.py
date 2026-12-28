#!/usr/bin/env python3
"""Copy the Rust MCP template to a new folder under a new name.

    python3 new_server.py weather-mcp ./weather-mcp

NOTICE and LICENSE keep their text: the Apache License requires it.
"""

import argparse
import re
import shutil
import subprocess
import sys
from pathlib import Path

TEMPLATE = "https://github.com/bsahane/rust-template-mcp-server.git"
# Links to where the code came from must survive the rename.
ORIGINS = re.compile(r"redhat-data-and-ai/template-mcp-server|rust-template-mcp-server")
KEEP = {"NOTICE", "LICENSE"}


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("name", help="lowercase words joined by hyphens, such as weather-mcp")
    parser.add_argument("folder", type=Path, help="must not exist yet")
    parser.add_argument("--template", default=TEMPLATE, help="git URL or local clone")
    args = parser.parse_args()
    # Also used as a Rust crate, a container image and a Kubernetes name.
    if not re.fullmatch(r"[a-z][a-z0-9]*(-[a-z0-9]+)+", args.name) or len(args.name) > 40:
        sys.exit("name: use 2 or more lowercase words joined by hyphens, at most 40 characters")
    if args.folder.exists():
        sys.exit(f"{args.folder} already exists")

    subprocess.run(
        ["git", "clone", "--quiet", "--depth", "1", "--", args.template, str(args.folder)],
        check=True,
    )
    root = args.folder.resolve()
    shutil.rmtree(root / ".git")
    # This skill builds servers from the template; the new server has no use for it.
    shutil.rmtree(root / ".claude", ignore_errors=True)

    words = args.name.split("-")
    names = {
        "template-mcp-server": args.name,
        "template_mcp_server": "_".join(words),
        "TemplateMcpServer": "".join(w.capitalize() for w in words),
        "Template MCP Server": " ".join("MCP" if w == "mcp" else w.capitalize() for w in words),
    }

    def rename(text: str) -> str:
        parts = re.split(f"({ORIGINS.pattern})", text)
        for i in range(0, len(parts), 2):
            for old, new in names.items():
                parts[i] = parts[i].replace(old, new)
        return "".join(parts)

    # Deepest first, so a folder is renamed after its contents.
    for path in sorted(root.rglob("*"), key=lambda p: len(p.parts), reverse=True):
        if path.is_file() and path.name not in KEEP:
            try:
                old = path.read_text(encoding="utf-8")
            except UnicodeDecodeError:
                continue  # an image
            if (new := rename(old)) != old:
                path.write_text(new, encoding="utf-8")
        if (new_name := rename(path.name)) != path.name:
            path.rename(path.with_name(new_name))

    cargo = root / "Cargo.toml"
    text = re.sub(r"^repository = .*\n", "", cargo.read_text(), flags=re.M)
    cargo.write_text(re.sub(r"^version = .*", 'version = "0.1.0"', text, count=1, flags=re.M))
    (root / "CHANGELOG.md").write_text("# Changelog\n\n## [Unreleased]\n\nFirst version.\n")
    # Keep the parts of the README that describe the server, not the template.
    readme = root / "README.md"
    sections = re.split(r"^(?=## )", readme.read_text(), flags=re.M)
    kept = [s for s in sections if s.startswith(("## Configuration", "## Documentation", "## License"))]
    readme.write_text(
        f"# {names['Template MCP Server']}\n\nTODO: what this server does, and its tools.\n\n"
        "## Quick start\n\n```bash\nmake container\n```\n\nOr, with Rust installed:\n\n"
        "```bash\nmake local\n```\n\nThen connect an MCP client to `http://localhost:5001/mcp`.\n\n" + "".join(kept)
    )
    # The crate name changes the order of imports and of Cargo.lock.
    subprocess.run(["cargo", "update", "--quiet", "--workspace"], cwd=root, check=True)
    subprocess.run(["cargo", "fmt"], cwd=root, check=True)
    print(f"Created {args.name} in {root}")


if __name__ == "__main__":
    main()
