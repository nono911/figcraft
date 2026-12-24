"""Select a successful tag build when retrying Publish from main."""
import os
import re
import sys

from publish import REPO, TAG, api, require


def select(tag, run_id):
    require(TAG.fullmatch(tag) and re.fullmatch(r"[1-9][0-9]*", run_id), "Invalid tag or run ID")
    commit = api(f"commits/refs/tags/{tag}")["sha"]
    path = f"actions/runs/{run_id}"
    run = api(path)
    require(run["event"] == "push" and run["status"] == "completed"
            and run["repository"]["full_name"] == run["head_repository"]["full_name"] == REPO
            and run["path"] == ".github/workflows/studio-release.yml"
            and run["head_branch"] == tag and run["head_sha"] == commit,
            "Expected the original tag push on this repository at the tagged commit")
    jobs = api(f"{path}/jobs?filter=all&per_page=100")["jobs"]
    builds = [job["run_attempt"] for job in jobs
              if job["name"] == "build" and job["conclusion"] == "success" and job["head_sha"] == commit]
    require(builds, "No successful build for this commit")
    attempt = max(builds)
    names = {f"studio-macos-arm64-{attempt}"}
    if attempt == 1:
        names.add("studio-macos-arm64")  # Legacy tag releases
    available = [a for a in api(f"{path}/artifacts")["artifacts"] if a["name"] in names and not a["expired"]]
    require(len(available) == 1, "Missing, ambiguous or expired artifact. Rebuild this tag instead.")
    return commit, available[0]["name"]


if __name__ == "__main__":
    sha, name = select(*sys.argv[1:])
    print(f"Reusing {name} from successful tag build {sys.argv[2]} at {sha}")
    with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as out:
        print(f"commit={sha}\nartifact={name}", file=out)
