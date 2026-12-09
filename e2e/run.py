#!/usr/bin/env python3
"""End-to-end check: generate a Dockerfile with ploypack, build it with plain `docker build`,
run the image and check it works.

An app passes when it answers HTTP on PORT, or, for an app with Railpack's `test.json`, when
its output contains every expected line. Builds run one at a time.

Usage: e2e/run.py [--build-only] PLOYPACK_BIN APP_DIR [APP_DIR ...]
"""

import json
import re
import subprocess
import sys
import time
import urllib.request

PORT = 8080
BUILD_ONLY = False


def sh(cmd, timeout=1500):
    return subprocess.run(cmd, capture_output=True, text=True, timeout=timeout)


def expected(app):
    try:
        raw = open(f"{app}/test.json").read()
    except FileNotFoundError:
        return None
    raw = re.sub(r"^\s*//.*$", "", raw, flags=re.M)  # JSONC comments
    raw = re.sub(r",(\s*[\]}])", r"\1", raw)  # and trailing commas
    cases = json.loads(raw)
    case = cases[0] if cases else {}
    out = case.get("expectedOutput")
    if out is None:
        # An HTTP check: no output to match, but its environment still applies.
        return {"lines": None, "envs": case.get("envs", {})} if case.get("envs") else None
    return {
        "lines": [out] if isinstance(out, str) else out,
        "envs": case.get("envs", {}),
    }


def answers(port, wait):
    end = time.time() + wait
    while time.time() < end:
        try:
            with urllib.request.urlopen(f"http://127.0.0.1:{port}/", timeout=3) as r:
                return r.status
        except urllib.error.HTTPError as e:
            return e.code
        except Exception:
            time.sleep(1)
    return None


def check(bin_, app, n):
    try:
        return check_one(bin_, app, n)
    finally:
        name = app.rstrip("/").split("/")[-1]
        sh(["docker", "rmi", "-f", f"ploypack-e2e/{name.lower()}:latest"])


def check_one(bin_, app, n):
    name = app.rstrip("/").split("/")[-1]
    tag = f"ploypack-e2e/{name.lower()}:latest"
    exp = expected(app)
    opts = []
    if exp and "RAILPACK_NODE_VERSION" in exp["envs"]:
        opts = ["--node-version", exp["envs"]["RAILPACK_NODE_VERSION"]]
    g = sh([bin_, "generate", app, *opts])
    if g.returncode != 0:
        return name, f"plan exit {g.returncode}: {g.stderr.strip().splitlines()[-1]}", None, None
    t0 = time.time()
    b = sh(["docker", "build", "--progress=plain", "-t", tag, "-f", f"{app}/.ploypack/Dockerfile", app])
    secs = round(time.time() - t0)
    if b.returncode != 0:
        tail = "\n".join((b.stdout + b.stderr).strip().splitlines()[-40:])
        return name, f"BUILD FAILED\n{tail}", secs, None
    size = sh(["docker", "image", "inspect", tag, "--format", "{{.Size}}"]).stdout.strip()
    size_mb = round(int(size) / 1e6) if size.isdigit() else None
    if BUILD_ONLY:
        return name, "ok (built)", secs, size_mb
    cname = f"ploypack-e2e-{n}"
    env = ["-e", f"PORT={PORT}"]
    for k, v in (exp or {}).get("envs", {}).items():
        env += ["-e", f"{k}={v}"]
    host_port = 18000 + n
    sh(["docker", "rm", "-f", cname])
    r = sh(["docker", "run", "-d", "-m", "512m", "--name", cname,
            "-p", f"127.0.0.1:{host_port}:{PORT}", *env, tag])
    if r.returncode != 0:
        return name, f"RUN FAILED {r.stderr.strip()[:200]}", secs, size_mb
    try:
        if exp and exp["lines"]:
            end = time.time() + 30
            logs = ""
            while time.time() < end:
                lg = sh(["docker", "logs", cname])
                logs = lg.stdout + lg.stderr
                if all(line in logs for line in exp["lines"]):
                    return name, "ok (output)", secs, size_mb
                time.sleep(1)
            missing = [line for line in exp["lines"] if line not in logs]
            return name, f"OUTPUT MISSING {missing} | {logs.strip()[-1500:]}", secs, size_mb
        status = answers(host_port, 60)
        if status is None:
            lg = sh(["docker", "logs", cname])
            return name, f"NO ANSWER | {(lg.stdout + lg.stderr).strip()[-1500:]}", secs, size_mb
        return name, f"ok (HTTP {status})", secs, size_mb
    finally:
        sh(["docker", "rm", "-f", cname])


def main():
    global BUILD_ONLY
    args = sys.argv[1:]
    if args and args[0] == "--build-only":
        BUILD_ONLY = True
        args = args[1:]
    bin_, apps = args[0], args[1:]
    failed = 0
    for n, app in enumerate(apps):
        name, result, secs, size = check(bin_, app, n)
        ok = result.startswith("ok")
        failed += not ok
        print(f"{'PASS' if ok else 'FAIL'} {name:40} build {secs}s size {size}MB  {result}", flush=True)
    print(f"{len(apps) - failed}/{len(apps)} passed")
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
