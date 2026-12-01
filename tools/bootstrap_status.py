"""The status page of OCaml's bootstrap (see .github/workflows/
bootstrap-status.yml): is boot/ocamlc on a branch of OCaml verified
(rebuilt from the sources by bootstrap/verify.py)?

    python3 tools/bootstrap_status.py plan --upstream DIR --site DIR
            [--ref BRANCH] [--commit SHA] [--force]

DIR (upstream): a clone of OCaml; DIR (site): the published site
(possibly empty); BRANCH: the branch of OCaml (default: trunk). Prints,
as `key=value` lines (for $GITHUB_OUTPUT): `head` (the commit of the
branch), `commit` (the commit to check: the last one of the branch that
changed boot/ocamlc, unless --commit), `run` (true if it must be
checked: not checked yet, or checked by an older camlpyrun that could
not verify it, or --force).

    python3 tools/bootstrap_status.py publish --site DIR --out DIR
            --upstream DIR --commit SHA [--ref BRANCH] [--head SHA]
            [--result FILE] [--log FILE] [--checking] [--run-url URL]
            [--repository R]

Makes the site in --out from the published one (--site): index.html (from
site/index.html), status.json, history.json, badge.json (for
shields.io), logs/. With --result (written by verify.py), the result of a
new check; with --checking, a check of --commit is in progress; otherwise
only the date of the last look at the branch is updated. --repository: this
repository on GitHub, OWNER/NAME (default: $GITHUB_REPOSITORY).
"""

import datetime
import json
import os
import shutil
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TEMPLATE = os.path.join(ROOT, "site", "index.html")


def git(repo, *args):
    return subprocess.run(["git", "-C", repo] + list(args), check=True,
                          capture_output=True, text=True).stdout.strip()


def now():
    return datetime.datetime.now(datetime.timezone.utc).strftime(
        "%Y-%m-%dT%H:%M:%SZ")


def load(path, default):
    try:
        with open(path) as f:
            return json.load(f)
    except (OSError, ValueError):
        return default


def camlpyrun_commit():
    return git(ROOT, "rev-parse", "HEAD")


def plan(upstream, site, ref="trunk", commit=None, force=False):
    head = git(upstream, "rev-parse", "origin/" + ref)
    if not commit:
        commit = git(upstream, "log", "-1", "--format=%H", head, "--",
                     "boot/ocamlc")
    status = load(os.path.join(site, "status.json"), {})
    run = (force or status.get("commit") != commit
           or status.get("state") in (None, "checking")
           or (status.get("state") == "unverified"
               and status.get("camlpyrun_commit") != camlpyrun_commit()))
    return {"head": head, "commit": commit, "run": "true" if run
            else "false"}


BADGE = {"verified": ("verified", "brightgreen"),
         "mismatch": ("MISMATCH", "red"),
         "unverified": ("not verified", "orange"),
         "checking": ("checking", "blue")}


def publish(site, out, upstream, commit, ref="trunk", head=None,
            result=None, log=None, checking=False, run_url=None,
            repository=None):
    status = load(os.path.join(site, "status.json"), {})
    history = load(os.path.join(site, "history.json"), [])
    if os.path.exists(out):
        shutil.rmtree(out)
    os.makedirs(os.path.join(out, "logs"))
    if os.path.isdir(os.path.join(site, "logs")):
        for name in os.listdir(os.path.join(site, "logs")):
            shutil.copy(os.path.join(site, "logs", name),
                        os.path.join(out, "logs", name))
    if result is not None:
        status = load(result, None)
        if status is None:
            raise SystemExit("no result in %s" % result)
        if log is not None and os.path.exists(log):
            name = "%s.log" % status["commit"][:12]
            shutil.copy(log, os.path.join(out, "logs", name))
            status["log"] = "logs/" + name
        status["run_url"] = run_url
        history = [h for h in history if h.get("commit") != status["commit"]]
        history.insert(0, {k: status.get(k) for k in (
            "state", "commit", "commit_date", "commit_subject", "boot",
            "finished", "log", "run_url", "failed_step")})
    elif checking:
        previous = status
        status = {
            "state": "checking", "commit": commit,
            "commit_date": git(upstream, "log", "-1", "--format=%cI",
                               commit),
            "commit_subject": git(upstream, "log", "-1", "--format=%s",
                                  commit),
            "boot": {tool: {"blob": git(upstream, "rev-parse",
                                        "%s:boot/%s" % (commit, tool))}
                     for tool in ("ocamlc", "ocamllex")},
            "camlpyrun_commit": camlpyrun_commit(),
            "started": now(), "run_url": run_url}
        if previous.get("state") in ("verified", "mismatch", "unverified"):
            status["previous"] = {k: previous.get(k) for k in (
                "state", "commit", "commit_date")}
    status["ref"] = ref
    if head is not None:
        status["branch"] = {"name": ref, "commit": head, "checked": now()}
    with open(os.path.join(out, "status.json"), "w") as f:
        json.dump(status, f, indent=2)
    with open(os.path.join(out, "history.json"), "w") as f:
        json.dump(history, f, indent=2)
    message, color = BADGE.get(status.get("state"), ("unknown", "lightgrey"))
    with open(os.path.join(out, "badge.json"), "w") as f:
        json.dump({"schemaVersion": 1, "label": "OCaml bootstrap",
                   "message": message, "color": color}, f)
    with open(TEMPLATE) as f:
        page = f.read()

    def embed(value):
        return json.dumps(value).replace("</", "<\\/")
    page = page.replace("__STATUS__", embed(status))
    page = page.replace("__HISTORY__", embed(history))
    page = page.replace("__REPOSITORY__", repository or os.environ.get(
        "GITHUB_REPOSITORY", "nojb/ocaml-bootstrap-check"))
    with open(os.path.join(out, "index.html"), "w") as f:
        f.write(page)
    # (GitHub Pages: no Jekyll processing)
    open(os.path.join(out, ".nojekyll"), "w").close()


def main(argv):
    if len(argv) < 2 or argv[1] not in ("plan", "publish"):
        print(__doc__)
        return 2
    command, args = argv[1], argv[2:]
    options, flags = {}, set()
    while args:
        a = args.pop(0)
        if a in ("--force", "--checking"):
            flags.add(a[2:])
        elif a.startswith("--") and args:
            options[a[2:].replace("-", "_")] = args.pop(0)
        else:
            print(__doc__)
            return 2
    if command == "plan":
        for key, value in plan(options["upstream"], options["site"],
                               options.get("ref") or "trunk",
                               options.get("commit") or None,
                               "force" in flags).items():
            print("%s=%s" % (key, value))
    else:
        publish(options["site"], options["out"], options["upstream"],
                options["commit"], options.get("ref") or "trunk",
                options.get("head"),
                options.get("result"), options.get("log"),
                "checking" in flags, options.get("run_url"),
                options.get("repository"))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
