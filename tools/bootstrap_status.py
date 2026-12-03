"""The status page of OCaml's bootstrap (see .github/workflows/
bootstrap-status.yml): is boot/ocamlc on each branch of OCaml (trunk and
the 5.x branches from 5.1) verified, i.e. rebuilt from the sources by
bootstrap/verify.py?

    python3 tools/bootstrap_status.py plan --upstream DIR --site DIR
            [--branches LIST] [--commit SHA] [--force]

DIR (upstream): a clone of OCaml (with its branches, origin/*); DIR
(site): the published site (possibly empty); LIST: the branches to look
at, separated by commas (default: trunk and every 5.x branch of the
clone, from 5.1). Prints, as `key=value` lines (for $GITHUB_OUTPUT):
`plan`, a JSON list with, for each branch, `ref`, `head` (its commit),
`commit` (the commit to check: the last one of the branch that changed
boot/ocamlc, or --commit, with a single branch) and `run` (true if it must
be checked: not checked yet, or checked by an older version of this checker
that could not verify it, or --force); `matrix`, the branches to check (those with
`run`), as a JSON list.

    python3 tools/bootstrap_status.py publish --site DIR --out DIR
            --upstream DIR --plan FILE [--checking] [--results DIR]
            [--run-url URL] [--repository R]

Makes the site in --out from the published one (--site): status.json,
history.json, badge.json (all branches) and badges/BRANCH.json (for
shields.io), logs/. The page, index.html, is that of --site (it loads
status.json and history.json): only `render` changes it. FILE: the plan (above).
With --checking, the branches of the plan to check are being checked.
Otherwise, the results are in DIR/BRANCH/result.json and verify.log
(written by verify.py); a branch to check without a result is
unverified (the check did not finish). For the other branches, only the
date of the last look is updated. --repository: this repository on
GitHub, OWNER/NAME (default: $GITHUB_REPOSITORY).

    python3 tools/bootstrap_status.py render --site DIR --out DIR
            [--repository R]

Makes the site in --out from the published one with this version of
site/index.html (the page) and of this script (the badges), without
changing the data (see .github/workflows/bootstrap-site.yml).

status.json is {"branches": {BRANCH: STATUS}, "updated": DATE}, where
STATUS is what verify.py writes (state, commit...) with `ref` and
`branch` (the head of the branch and when it was looked at); history.json
is a list of results, the most recent first, each with its `ref`.
"""

import datetime
import json
import os
import re
import shutil
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TEMPLATE = os.path.join(ROOT, "site", "index.html")
# The branches looked at (besides trunk): 5.x from 5.1. (5.0 needed code
# of its own, and its C runtime does not compile as C23, the default of
# GCC 15: it is end-of-life, and was dropped.)
BRANCH = re.compile(r"5\.([1-9]\d*)")
# The branch of the single-branch status.json, before there were several
OLD_REF = "5.5"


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


def checker_commit():
    return git(ROOT, "rev-parse", "HEAD")


def checker_commit_of(status):
    """The commit of this repository that made a status (camlpyrun_commit
    in those made before camlpyrun and byterun were removed)."""
    return status.get("checker_commit", status.get("camlpyrun_commit"))


def branch_key(ref):
    """trunk first, then the most recent version first."""
    if ref == "trunk":
        return (0,)
    return (1,) + tuple(-int(n) if n.isdigit() else 0
                        for n in ref.split("."))


def branches(upstream):
    """trunk and the 5.x branches of the clone."""
    refs = git(upstream, "for-each-ref", "--format=%(refname:short)",
               "refs/remotes/origin").split()
    names = [r[len("origin/"):] for r in refs if r.startswith("origin/")]
    return sorted((n for n in names if supported(n)), key=branch_key)


def supported(ref):
    return ref == "trunk" or BRANCH.fullmatch(ref) is not None


def load_status(site):
    """status.json and history.json of the site (those written for a
    single branch are read as that of OLD_REF)."""
    status = load(os.path.join(site, "status.json"), {})
    history = load(os.path.join(site, "history.json"), [])
    if "branches" not in status:
        ref = status.get("ref") or OLD_REF
        status = {"branches": {ref: status} if status.get("state") else {}}
        for h in history:
            h.setdefault("ref", ref)
    # (branches no longer looked at)
    status["branches"] = {ref: s for ref, s in status["branches"].items()
                          if supported(ref)}
    history = [h for h in history if supported(h.get("ref"))]
    return status, history


def plan(upstream, site, refs=None, commit=None, force=False):
    refs = refs or branches(upstream)
    if commit and len(refs) != 1:
        raise SystemExit("--commit: with a single branch")
    status, _ = load_status(site)
    result = []
    for ref in refs:
        head = git(upstream, "rev-parse", "origin/" + ref)
        check = commit or git(upstream, "log", "-1", "--format=%H", head,
                              "--", "boot/ocamlc")
        s = status["branches"].get(ref, {})
        run = (force or s.get("commit") != check
               or s.get("state") in (None, "checking")
               or (s.get("state") == "unverified"
                   and checker_commit_of(s) != checker_commit()))
        result.append({"ref": ref, "head": head, "commit": check,
                       "run": run})
    return result


BADGE = {"verified": ("verified", "brightgreen"),
         "mismatch": ("MISMATCH", "red"),
         "unverified": ("not verified", "lightgrey"),
         "checking": ("checking", "blue")}


def badge(label, message, color):
    return {"schemaVersion": 1, "label": label, "message": message,
            "color": color}


def overall_badge(statuses):
    """One badge for all the branches. A branch being checked counts with
    its previous result, if any."""
    states = [s.get("state") if s.get("state") != "checking"
              else (s.get("previous") or {}).get("state", "checking")
              for s in statuses]
    label = "OCaml bootstrap"
    if not states:
        return badge(label, "unknown", "lightgrey")
    if "mismatch" in states:
        return badge(label, "MISMATCH", "red")
    verified = states.count("verified")
    if verified == len(states):
        return badge(label, "verified", "brightgreen")
    return badge(label, "%d/%d verified" % (verified, len(states)),
                 "yellowgreen" if verified else "lightgrey")


def checking_status(upstream, commit, previous, run_url):
    status = {
        "state": "checking", "commit": commit,
        "commit_date": git(upstream, "log", "-1", "--format=%cI", commit),
        "commit_subject": git(upstream, "log", "-1", "--format=%s", commit),
        "boot": {tool: {"blob": git(upstream, "rev-parse",
                                    "%s:boot/%s" % (commit, tool))}
                 for tool in ("ocamlc", "ocamllex")},
        "checker_commit": checker_commit(),
        "started": now(), "run_url": run_url}
    if previous.get("state") in ("verified", "mismatch", "unverified"):
        status["previous"] = {k: previous.get(k) for k in (
            "state", "commit", "commit_date")}
    return status


HISTORY_KEYS = ("ref", "state", "commit", "commit_date", "commit_subject",
                "boot", "finished", "log", "run_url", "failed_step",
                "version_from_binary")


def publish(site, out, upstream, plan_file, checking=False, results=None,
            run_url=None, repository=None):
    status, history = load_status(site)
    entries = load(plan_file, None)
    if entries is None:
        raise SystemExit("no plan in %s" % plan_file)
    start(site, out)
    for entry in entries:
        ref, commit = entry["ref"], entry["commit"]
        s = status["branches"].get(ref, {})
        if entry["run"] and checking:
            s = checking_status(upstream, commit, s, run_url)
        elif entry["run"]:
            directory = os.path.join(results or "", ref)
            result = load(os.path.join(directory, "result.json"), None)
            if result is None:
                result = {"state": "unverified", "commit": commit,
                          "failed_step": "workflow",
                          "error": "the check did not finish (see the "
                                   "workflow run)"}
                for k in ("commit_date", "commit_subject", "boot",
                          "checker_commit", "started"):
                    if s.get("commit") == commit and k in s:
                        result[k] = s[k]
                result["finished"] = now()
            log = os.path.join(directory, "verify.log")
            if os.path.exists(log):
                name = "%s-%s.log" % (ref, commit[:12])
                shutil.copy(log, os.path.join(out, "logs", name))
                result["log"] = "logs/" + name
            result["run_url"] = run_url
            s = result
            s["ref"] = ref
            history = [h for h in history
                       if (h.get("ref"), h.get("commit")) != (ref, commit)]
            history.insert(0, {k: s.get(k) for k in HISTORY_KEYS
                               if s.get(k) is not None})
        s["ref"] = ref
        s["branch"] = {"name": ref, "commit": entry["head"],
                       "checked": now()}
        status["branches"][ref] = s
    status["branches"] = {ref: status["branches"][ref] for ref in
                          sorted(status["branches"], key=branch_key)}
    status["updated"] = now()
    write(out, status, history)
    keep_page(site, out, repository)


def render(site, out, repository=None):
    """The site in --out: that of --site, with the page and the badges
    made again (by this version of the template and of this script), the
    data unchanged."""
    status, history = load_status(site)
    start(site, out)
    write(out, status, history)
    write_page(out, repository)


def start(site, out):
    """A new site in `out`, with the logs of `site`."""
    if os.path.exists(out):
        shutil.rmtree(out)
    os.makedirs(os.path.join(out, "logs"))
    os.makedirs(os.path.join(out, "badges"))
    if os.path.isdir(os.path.join(site, "logs")):
        for name in os.listdir(os.path.join(site, "logs")):
            shutil.copy(os.path.join(site, "logs", name),
                        os.path.join(out, "logs", name))


# In the page (site/index.html), which loads its data (status.json,
# history.json): a page without it embedded its data
LOADS_DATA = "<!-- loads status.json -->"


def write(out, status, history):
    """The data: status.json, history.json, the badges."""
    with open(os.path.join(out, "status.json"), "w") as f:
        json.dump(status, f, indent=2)
    with open(os.path.join(out, "history.json"), "w") as f:
        json.dump(history, f, indent=2)
    with open(os.path.join(out, "badge.json"), "w") as f:
        json.dump(overall_badge(list(status["branches"].values())), f)
    for ref, s in status["branches"].items():
        message, color = BADGE.get(s.get("state"), ("unknown", "lightgrey"))
        with open(os.path.join(out, "badges", ref + ".json"), "w") as f:
            json.dump(badge("OCaml %s bootstrap" % ref, message, color), f)
    # (GitHub Pages: no Jekyll processing)
    open(os.path.join(out, ".nojekyll"), "w").close()


def write_page(out, repository=None):
    """index.html, from site/index.html."""
    with open(TEMPLATE) as f:
        page = f.read()
    page = page.replace("__REPOSITORY__", repository or os.environ.get(
        "GITHUB_REPOSITORY", "nojb/ocaml-bootstrap-check"))
    with open(os.path.join(out, "index.html"), "w") as f:
        f.write(page)


def keep_page(site, out, repository=None):
    """index.html of `site` (deployed by `render`), unless there is none
    or it is an older one, which embedded its data."""
    try:
        with open(os.path.join(site, "index.html")) as f:
            page = f.read()
    except OSError:
        page = ""
    if LOADS_DATA in page:
        with open(os.path.join(out, "index.html"), "w") as f:
            f.write(page)
    else:
        write_page(out, repository)


def main(argv):
    if len(argv) < 2 or argv[1] not in ("plan", "publish", "render"):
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
        refs = [r.strip() for r in (options.get("branches") or "").split(",")
                if r.strip()]
        entries = plan(options["upstream"], options["site"], refs or None,
                       options.get("commit") or None, "force" in flags)
        print("plan=%s" % json.dumps(entries))
        print("matrix=%s" % json.dumps(
            [{"ref": e["ref"], "commit": e["commit"]}
             for e in entries if e["run"]]))
    elif command == "render":
        render(options["site"], options["out"], options.get("repository"))
    else:
        publish(options["site"], options["out"], options["upstream"],
                options["plan"], "checking" in flags, options.get("results"),
                options.get("run_url"), options.get("repository"))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
