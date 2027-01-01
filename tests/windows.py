"""Exercise the Windows GUI-subsystem executable with explicit process pipes."""
import pathlib
import subprocess
import tomllib

version = tomllib.loads(pathlib.Path("Cargo.toml").read_text(encoding="utf-8"))["package"]["version"]
binary = pathlib.Path("target/release/airarco.exe").resolve()
if b"Microsoft.Windows.Common-Controls" not in binary.read_bytes():
    raise SystemExit("Common Controls v6 manifest is absent")
result = subprocess.run(
    [binary, "--version"], input=b"", capture_output=True, timeout=20, check=False
)
print(f"expected AirArco {version}, exit={result.returncode:#x}, "
      f"stdout={result.stdout!r}, stderr={result.stderr!r}")
if result.returncode or result.stdout.strip() != f"AirArco {version}".encode():
    raise SystemExit("The packaged executable must report the manifest version")
