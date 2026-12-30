"""Collect the license files supplied with locked Linux dependencies."""
import json
import sys
from collections import defaultdict
from pathlib import Path


def documents(directory):
    for item in directory.iterdir():
        if item.name.lower().startswith(("licen", "copying", "unlicense", "copyright", "notice", "authors")):
            if item.is_file():
                yield item
            elif item.is_dir():
                yield from (f for f in item.rglob("*") if f.is_file())


notices = defaultdict(list)
entries = []
for package in json.loads(Path(sys.argv[1]).read_text())["packages"]:
    if not package["source"]:
        continue
    name, version = package["name"], package["version"]
    crate = f"{name} {version}"
    entries.append(f"{crate}   {package['license']}   https://crates.io/crates/{name}/{version}")
    base = Path(package["manifest_path"]).parent
    for file in documents(base):
        content = file.read_text(errors="replace").strip()
        if content and "\0" not in content:
            notices[content].append(f"{crate} ({file.relative_to(base)})")

with Path(sys.argv[2]).open("w") as output:
    print("AirArco for Linux\n\nRust dependencies, including build dependencies\n", file=output)
    print("\n".join(sorted(entries)), file=output)
    print("\nLicense and notice files supplied by the crates\n", file=output)
    for content, crates in notices.items():
        print("=" * 72, "\n".join(sorted(crates)), "", content, "", sep="\n", file=output)
