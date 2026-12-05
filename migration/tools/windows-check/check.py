import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

TARGET = "x86_64-pc-windows-gnu"
CARGO = ["cargo"]
LOCKED = ["--offline", "--locked"]


def dependency_order(metadata):
    packages = {p["id"]: p for p in metadata["packages"]}
    members = set(metadata["workspace_members"])
    dependencies = {
        node["id"]: {
            dep["pkg"] for dep in node["deps"]
            if dep["pkg"] in members and any(k["kind"] != "dev" for k in dep["dep_kinds"])
        }
        for node in metadata["resolve"]["nodes"] if node["id"] in members
    }
    ordered = []
    while dependencies:
        ready = sorted((p for p, deps in dependencies.items() if not deps),
                       key=lambda p: packages[p]["name"])
        if not ready:
            raise ValueError("cycle in workspace build dependencies")
        ordered.extend(packages[p] for p in ready)
        for p in ready:
            del dependencies[p]
        for deps in dependencies.values():
            deps.difference_update(ready)
    return ordered, packages


def cargo_run(operation, package, target_args, options=()):
    command = [*CARGO, operation, *LOCKED, "--jobs", "2", "--message-format=json",
               "-p", package["name"], *target_args, *options]
    result = subprocess.run(command, capture_output=True, text=True, errors="replace")
    events = [json.loads(line) for line in result.stdout.splitlines() if line.startswith("{")]
    errors = [event for event in events if event["reason"] == "compiler-message"
              and event["message"]["level"] == "error"]
    return result, events, errors


def diagnostic_key(event):
    message = event["message"]
    code = message["code"]["code"] if message.get("code") else None
    locations = tuple((span["file_name"], span["line_start"], span["column_start"])
                      for span in message["spans"] if span["is_primary"])
    return event["package_id"], code, message["message"], locations


def package_name(package_id, packages):
    package = packages.get(package_id)
    return package["name"] if package else package_id


def report_errors(errors, packages, seen):
    for event in errors:
        key = diagnostic_key(event)
        name = package_name(event["package_id"], packages)
        if key in seen:
            _, code, message, locations = key
            where = ", ".join(f"{file}:{line}:{col}" for file, line, col in locations)
            if not where:
                where = event["target"]["src_path"]
            print(f"  {name}: {where}: {code or 'error'}: {message} (repeated)")
        else:
            print(f"{name}:", flush=True)
            message = event["message"]
            print((message["rendered"] or message["message"]).rstrip())
            seen.add(key)


def checks(ordered, packages, wip):
    counts = dict(compiles=0, fails=0, unfinished=0)
    successes = []
    seen = set()
    for package in ordered:
        name = package["name"]
        print(f"\n== Windows cargo check -p {name} ==", flush=True)
        result, _, errors = cargo_run("check", package, ["--target", TARGET])
        if result.returncode == 0:
            print(f"COMPILES {name}")
            successes.append(package)
            counts["compiles"] += 1
            continue

        own_errors = [error for error in errors if error["package_id"] == package["id"]]
        if name in wip and own_errors:
            print(f"Native check to classify diagnostics in {name}", flush=True)
            _, _, native_errors = cargo_run("check", package, [])
            native_keys = {diagnostic_key(error) for error in native_errors}
            same = [error for error in own_errors if diagnostic_key(error) in native_keys]
        else:
            same = []

        build_script_failed = "error: failed to run custom build command" in result.stderr
        if same:
            print(f"UNFINISHED {name}: {len(same)} same source errors on native Linux")
        report_errors(errors, packages, seen)
        if not errors or build_script_failed:
            print(result.stderr.rstrip())

        if errors and len(same) == len(errors) and not build_script_failed:
            counts["unfinished"] += 1
        else:
            blockers = sorted({package_name(error["package_id"], packages) for error in errors
                               if error["package_id"] != package["id"]})
            suffix = f" (diagnostics from {', '.join(blockers)})" if blockers else ""
            print(f"DOES NOT COMPILE {name}{suffix}")
            counts["fails"] += 1
    print(f"\nWindows crates: {counts['compiles']} compile, {counts['fails']} fail, "
          f"{counts['unfinished']} unfinished", flush=True)
    return successes, counts["fails"] + counts["unfinished"]


def build_wine_tests(successes, packages):
    failed = 0
    executables = []
    seen = set()
    for package in successes:
        name = package["name"]
        print(f"\n== Windows build unit tests -p {name} ==", flush=True)
        result, events, errors = cargo_run("test", package, ["--target", TARGET],
                                           ["--lib", "--bins", "--no-run"])
        for event in events:
            if (event["reason"] == "compiler-artifact" and event["package_id"] == package["id"]
                    and event["profile"]["test"] and event["executable"]):
                directory = Path(package["manifest_path"]).parent
                executables.append(f"{name}\t{directory}\t{event['executable']}\n")
        if result.returncode:
            failed += 1
            report_errors(errors, packages, seen)
            if not errors or "error: failed to run custom build command" in result.stderr:
                print(result.stderr.rstrip())
            print(f"TEST BUILD FAILED {name}")
    Path("/work/wine-tests.tsv").write_text("".join(executables))
    print(f"\nWindows unit-test builds: {len(successes) - failed} crates built, {failed} failed, "
          f"{len(executables)} executables", flush=True)
    return failed


def main():
    subprocess.run(["rustc", "--version"], check=True)
    subprocess.run(["x86_64-w64-mingw32-gcc-posix", "-dumpfullversion"], check=True)
    metadata = json.loads(subprocess.check_output([
        *CARGO, "metadata", *LOCKED, "--filter-platform", TARGET, "--format-version", "1",
    ]))
    ordered, packages = dependency_order(metadata)
    wip = os.environ.get("WINDOWS_CHECK_WIP", "").split()
    if absent := sorted(set(wip) - {package["name"] for package in ordered}):
        print(f"Named work in progress absent from snapshot: {', '.join(absent)}", flush=True)
    successes, failed = checks(ordered, packages, wip)
    if sys.argv[1] == "1":
        failed += build_wine_tests(successes, packages)
    return int(failed != 0)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="felan-windows-check.", dir="/tmp") as root:
        for env, name in [("HOME", "home"), ("TMPDIR", "tmp"), ("FELAN_AGENT_DIR", "agent")]:
            directory = Path(root) / name
            directory.mkdir(mode=0o700)
            os.environ[env] = str(directory)
        os.environ["FELAN_DAEMON_FIXTURE_HOST_IO"] = "1"
        sys.exit(main())
