"""Stage the native release and its GTK data. Run from the repository root."""
import json
import os
from pathlib import Path
import platform
import shutil
import struct
import subprocess
import sys

stage = Path("target/bundle").resolve()
dist = Path("target/installers").resolve()
version = json.loads(subprocess.check_output(["cargo", "metadata", "--no-deps", "--format-version=1", "--locked"]))["packages"][0]["version"]


def output(*args):
    return subprocess.check_output(args, text=True).strip()


def notices(folder, dest):
    for path in folder.iterdir():
        if path.is_file() and path.name.upper().startswith(("COPYING", "LICENSE", "NOTICE", "LICENCE")):
            dest.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(path, dest / path.name)


def resources(root, prefix):
    share = root / "share"
    schemas = Path("glib-2.0/schemas")
    (share / schemas).mkdir(parents=True)
    for source in (prefix / "share" / schemas).glob("org.gtk.gtk4.*.gschema.xml"):
        shutil.copy(source, share / schemas)
    subprocess.run(["glib-compile-schemas", "--strict", share / schemas], check=True)
    assert (share / schemas / "gschemas.compiled").exists()
    icons = prefix / "share/icons/Adwaita"
    shutil.copytree(icons / "symbolic", share / "icons/Adwaita/symbolic")
    shutil.copy(icons / "index.theme", share / "icons/Adwaita")
    fallback = prefix / "share/icons/hicolor/index.theme"
    if fallback.exists():
        (share / "icons/hicolor").mkdir()
        shutil.copy(fallback, share / "icons/hicolor")

    licenses = share / "licenses"
    licenses.mkdir()
    shutil.copyfile("LICENSE", licenses / "Minnow.txt")
    shutil.copyfile("src/icons/LICENSE", licenses / "Lucide.txt")
    shutil.copyfile("src/fonts/OFL.txt", licenses / "Funnel.txt")
    host = next(line.split()[1] for line in output("rustc", "-vV").splitlines() if line.startswith("host:"))
    metadata = json.loads(output("cargo", "metadata", "--format-version=1", "--locked", "--filter-platform", host))
    with (licenses / "Rust.txt").open("w", encoding="utf-8") as index:
        for pkg in metadata["packages"]:
            if pkg["name"] == "minnow":
                continue
            name = f'{pkg["name"]}-{pkg["version"]}'
            print(name, pkg["license"] or "", pkg["repository"] or "", file=index)
            notices(Path(pkg["manifest_path"]).parent, licenses / name)
    return licenses


def icon(size):
    return subprocess.check_output(["rsvg-convert", "-w", str(size), "-h", str(size), "src/icon.svg"])


def windows():
    prefix = Path(shutil.which("glib-compile-schemas")).parents[1]
    licenses = resources(stage, prefix)
    # Product metadata for Authenticode. Build the executable from this checkout.
    if "--build" in sys.argv:
        rc = Path("packaging/windows.rc").read_text()
        rc = rc.replace("@VERSION@", version).replace("@NUMBERS@", version.replace(".", ","))
        Path("target/minnow.rc").write_text(rc)
        subprocess.run(["windres", "-i", "target/minnow.rc", "-o", "target/minnow.res.o"], check=True)
        subprocess.run(["cargo", "rustc", "--release", "--locked", "--bin", "minnow",
                        "--", "-C", "link-arg=target/minnow.res.o"], check=True)
    binary = stage / "bin/minnow.exe"
    binary.parent.mkdir()
    shutil.copy("target/release/minnow.exe", binary)
    # Walk PE imports recursively. Never pick a DLL from the CI runner's PATH.
    import pefile
    pending = [binary]
    while pending:
        with pefile.PE(str(pending.pop()), fast_load=True) as pe:
            pe.parse_data_directories(directories=[pefile.DIRECTORY_ENTRY["IMAGE_DIRECTORY_ENTRY_IMPORT"]])
            for dep in getattr(pe, "DIRECTORY_ENTRY_IMPORT", []):
                name = dep.dll.decode("ascii")
                src = prefix / "bin" / name
                dest = binary.parent / name
                if src.is_file() and not dest.exists():
                    shutil.copy(src, dest)
                    pending.append(dest)
    shutil.copytree(prefix / "share/licenses", licenses / "MSYS2")
    images = [(n, icon(n)) for n in (16, 32, 48, 64, 128, 256)]
    data = struct.pack("<HHH", 0, 1, len(images))
    offset = 6 + 16 * len(images)
    for size, png in images:
        data += struct.pack("<BBBBHHII", size % 256, size % 256, 0, 0, 1, 32, len(png), offset)
        offset += len(png)
    (stage / "minnow.ico").write_bytes(data + b"".join(png for _, png in images))
    if "--store" in sys.argv:
        (stage / "Assets").mkdir()
        for size in (44, 50, 150):
            (stage / "Assets" / f"Logo{size}.png").write_bytes(icon(size))


def linux():
    licenses = resources(stage, Path("/usr"))
    binary = stage / "bin/minnow"
    binary.parent.mkdir()
    shutil.copy("target/release/minnow", binary)
    lib = stage / "lib"
    lib.mkdir()
    # Ship a matching loader and libc, isolated to Minnow's process. This
    # avoids requiring a host as recent as the distribution building GTK.
    packages = {"adwaita-icon-theme"}
    for line in output("ldd", binary).splitlines():
        if "not found" in line:
            raise RuntimeError(line)
        name = line.split("=>")[-1].strip().split()[0]
        if name.startswith("/"):
            src = Path(name)
            shutil.copy(src, lib / src.name)
            packages.add(output("rpm", "-qf", "--qf", "%{NAME}", src.resolve()))
    assert (lib / "ld-linux-x86-64.so.2").is_file()
    for path in output("rpm", "-qL", *sorted(packages)).splitlines():
        src = Path(path)
        if src.is_file() and src.is_relative_to("/usr/share/licenses"):
            dest = licenses / "Fedora" / src.relative_to("/usr/share/licenses")
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(src, dest)
    (licenses / "Fedora.txt").write_text(output("rpm", "-q", "--qf", "%{SOURCERPM}  %{LICENSE}  %{URL}\\n", *sorted(packages)))
    (stage / "minnow.png").write_bytes(icon(256))
    shutil.copy("packaging/linux-launch.sh", stage / "minnow")
    (stage / "minnow").chmod(0o755)
    subprocess.run(["bash", "packaging/linux.sh", version], check=True)


if __name__ == "__main__":
    if stage.exists():
        shutil.rmtree(stage)
    stage.mkdir(parents=True)
    dist.mkdir(parents=True, exist_ok=True)
    if sys.platform == "darwin":
        import macos
        macos.build(stage, dist, version, resources, notices, icon)
    elif os.name == "nt":
        windows()
    elif sys.platform == "linux" and platform.machine() == "x86_64":
        linux()
    else:
        raise SystemExit("Unsupported package host")
