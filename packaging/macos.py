"""Build a relocatable app, ad-hoc sign nested code first, then create a pkg."""
from pathlib import Path
import platform
import plistlib
import shutil
import subprocess


def output(*args):
    return subprocess.check_output(args, text=True).strip()


def run(*args):
    subprocess.run(args, check=True)


def libraries(executable, frameworks, prefix, licenses, notices):
    frameworks.mkdir()
    pending = [(Path("target/release/minnow").resolve(), executable)]
    known = {}
    formulae = set()
    while pending:
        source, target = pending.pop()
        shutil.copy(source, target)
        target.chmod(0o755)
        changes = []
        lines = output("otool", "-L", source).splitlines()[1:]
        if target != executable:
            # The first entry on a dylib is its own install name.
            lines = lines[1:]
            changes += ["-id", "@rpath/" + target.name]
        for line in lines:
            old = line.strip().split(" (compatibility")[0]
            if old.startswith(("/usr/lib/", "/System/Library/")):
                continue
            path = Path(old.replace("@loader_path", str(source.parent)))
            if old.startswith("@rpath/"):
                name = old.removeprefix("@rpath/")
                candidates = [source.parent / name, prefix / "lib" / name]
                candidates.extend(prefix.glob("opt/*/lib/" + name))
                path = next(p for p in candidates if p.is_file())
            path = path.resolve(strict=True)
            if path.name not in known:
                known[path.name] = path
                pending.append((path, frameworks / path.name))
                if path.is_relative_to(prefix / "Cellar"):
                    formula, version = path.relative_to(prefix / "Cellar").parts[:2]
                    formulae.add((formula, version))
            elif known[path.name] != path:
                raise RuntimeError(f"Conflicting libraries named {path.name}")
            relative = "../Frameworks/" if target == executable else ""
            changes += ["-change", old, "@loader_path/" + relative + path.name]
        if changes:
            run("install_name_tool", *changes, target)
        if target != executable:
            run("codesign", "--force", "--sign", "-", "--timestamp=none", target)
    for formula in ("adwaita-icon-theme", "gtk4"):
        folder = (prefix / "opt" / formula).resolve()
        formulae.add((formula, folder.name))
    for name, version in sorted(formulae):
        notices(prefix / "Cellar" / name / version, licenses / f"{name}-{version}")
    (licenses / "Homebrew.txt").write_text("".join(
        f"{name} {v} https://formulae.brew.sh/formula/{name}\n" for name, v in sorted(formulae)))
    for binary in [executable, *frameworks.iterdir()]:
        for line in output("otool", "-L", binary).splitlines()[1:]:
            if not line.strip().startswith(("/usr/lib/", "/System/Library/", "@loader_path/", "@rpath/")):
                raise RuntimeError(f"Unbundled library in {binary}: {line}")


def build(stage, dist, version, resources, notices, icon):
    prefix = Path(output("brew", "--prefix"))
    root = stage / "root"
    app = root / "Minnow.app"
    contents = app / "Contents"
    executable = contents / "MacOS/minnow"
    executable.parent.mkdir(parents=True)
    assets = contents / "Resources"
    licenses = resources(assets, prefix)
    # Pango's Core Text backend reads app fonts registered by macOS.
    shutil.copytree("src/fonts", assets / "Fonts")
    images = stage / "Minnow.iconset"
    images.mkdir()
    for size in (16, 32, 128, 256, 512):
        for scale, suffix in [(1, ""), (2, "@2x")]:
            (images / f"icon_{size}x{size}{suffix}.png").write_bytes(icon(size * scale))
    run("iconutil", "-c", "icns", images, "-o", assets / "Minnow.icns")
    identifier = "io.github.minnow.Torrents"
    info = {
        "CFBundleIdentifier": identifier, "CFBundleDisplayName": "Minnow",
        "CFBundleName": "Minnow", "CFBundleExecutable": "minnow",
        "CFBundleIconFile": "Minnow.icns", "CFBundlePackageType": "APPL",
        "ATSApplicationFontsPath": "Fonts/",
        "CFBundleShortVersionString": version, "CFBundleVersion": version,
        "LSApplicationCategoryType": "public.app-category.utilities",
        "LSMinimumSystemVersion": platform.mac_ver()[0].split(".")[0] + ".0",
        "NSHighResolutionCapable": True,
        "CFBundleDocumentTypes": [{"CFBundleTypeName": "BitTorrent file",
            "CFBundleTypeExtensions": ["torrent"], "CFBundleTypeRole": "Viewer",
            "LSHandlerRank": "Alternate"}],
        "CFBundleURLTypes": [{"CFBundleURLName": "Magnet link", "CFBundleURLSchemes": ["magnet"]}],
    }
    (contents / "Info.plist").write_bytes(plistlib.dumps(info))
    libraries(executable, contents / "Frameworks", prefix, licenses, notices)
    run("codesign", "--force", "--sign", "-", "--timestamp=none", app)
    run("codesign", "--verify", "--strict", "--deep", app)
    component = stage / "components.plist"
    run("pkgbuild", "--analyze", "--root", root, component)
    entries = plistlib.loads(component.read_bytes())
    for entry in entries:
        entry.update(BundleIsRelocatable=False, BundleOverwriteAction="upgrade")
    component.write_bytes(plistlib.dumps(entries))
    package = dist / f"Minnow-{version}-macOS-{platform.machine()}.pkg"
    run("pkgbuild", "--root", root, "--component-plist", component,
        "--identifier", identifier, "--version", version, "--install-location", "/Applications", package)
