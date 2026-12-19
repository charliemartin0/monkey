#!/usr/bin/python3
import json
import os
import sys

args = sys.argv[1:]
log_path = os.environ.get("FAKE_GH_LOG")
if log_path:
    with open(log_path, "a") as log:
        log.write(" ".join(args) + "\n")
        log.write(
            "env:GH_TOKEN=%s GITHUB_TOKEN=%s\n"
            % (
                "set" if os.environ.get("GH_TOKEN") else "unset",
                "set" if os.environ.get("GITHUB_TOKEN") else "unset",
            )
        )

scenario = os.environ.get("FAKE_GH_SCENARIO", "ok")
if scenario == "logged_out":
    sys.stderr.write(
        "To get started with GitHub CLI, please run:  gh auth login\n"
    )
    sys.exit(1)
if scenario == "refused":
    sys.stderr.write(
        "HTTP 502: upstream https://x-access-token:ghp_supersecret@github.com/acme/demo.git denied\n"
    )
    sys.exit(1)


def opt(name, default=None):
    if name in args:
        index = args.index(name)
        if index + 1 < len(args):
            return args[index + 1]
    return default


if args and args[0] == "auth":
    # the logged-out scenario never reaches here: the early check answers it
    print("Logged in to github.com account charlie (keyring)")
    sys.exit(0)

if args and args[0] == "pr":
    command = args[1] if len(args) > 1 else ""
    if command == "view":
        number = args[2] if len(args) > 2 else "0"
        repo = opt("--repo", "acme/demo")
        fields = opt("--json", "")
        if "statusCheckRollup" in fields:
            print(
                json.dumps(
                    {
                        "statusCheckRollup": [
                            {
                                "__typename": "CheckRun",
                                "name": "build",
                                "status": "COMPLETED",
                                "conclusion": "FAILURE",
                                "detailsUrl": "https://github.com/%s/runs/9" % repo,
                            },
                            {
                                "__typename": "CheckRun",
                                "name": "lint",
                                "status": "COMPLETED",
                                "conclusion": "SUCCESS",
                                "detailsUrl": "https://github.com/%s/runs/8" % repo,
                            },
                            {
                                "__typename": "StatusContext",
                                "context": "ci/pending",
                                "state": "PENDING",
                                "targetUrl": "https://ci.example/1",
                            },
                        ]
                    }
                )
            )
        else:
            print(
                json.dumps(
                    {
                        "title": "Add PR tools",
                        "state": "OPEN",
                        "isDraft": True,
                        "url": "https://github.com/%s/pull/%s" % (repo, number),
                        "baseRefName": "main",
                        "headRefName": "feat/pr-tools",
                        "mergeable": "MERGEABLE",
                        "reviewDecision": "APPROVED",
                        "latestReviews": [
                            {"state": "APPROVED", "author": {"login": "ada"}}
                        ],
                        "additions": 40,
                        "deletions": 7,
                        "body": "body from gh",
                    }
                )
            )
        sys.exit(0)
    if command == "list":
        repo = opt("--repo", "acme/demo") or opt("-R", "acme/demo")
        state_filter = opt("--state", "open") or opt("-s", "open")
        if repo == "acme/broken":
            sys.stderr.write(
                "HTTP 502: upstream rejected https://x-access-token:ghp_supersecret@github.com/acme/broken.git denied github_pat_abc123\n"
            )
            sys.exit(1)

        def check(name, conclusion):
            if conclusion in ("SUCCESS", "FAILURE"):
                return {
                    "__typename": "CheckRun",
                    "name": name,
                    "status": "COMPLETED",
                    "conclusion": conclusion,
                    "detailsUrl": "https://github.com/%s/runs/1" % repo,
                }
            return {
                "__typename": "CheckRun",
                "name": name,
                "status": "IN_PROGRESS",
                "conclusion": "",
                "detailsUrl": "https://github.com/%s/runs/2" % repo,
            }

        def row(number, title, state, draft, author, head, additions, deletions, created, updated, checks):
            return {
                "number": number,
                "title": title,
                "state": state,
                "isDraft": draft,
                "url": "https://github.com/%s/pull/%d" % (repo, number),
                "author": {"login": author},
                "baseRefName": "main",
                "headRefName": head,
                "additions": additions,
                "deletions": deletions,
                "createdAt": created,
                "updatedAt": updated,
                "statusCheckRollup": checks,
            }

        rows = []
        if repo == "acme/alpha":
            if state_filter == "open":
                rows = [
                    row(
                        21,
                        "Add global pulls wire",
                        "OPEN",
                        False,
                        "ada",
                        "feat/pulls-wire",
                        120,
                        14,
                        "2026-12-18T10:00:00Z",
                        "2026-12-19T00:30:00Z",
                        [check("build", "SUCCESS"), check("lint", "SUCCESS"), check("test", "SUCCESS")],
                    ),
                    row(
                        20,
                        "PR list choreography",
                        "OPEN",
                        True,
                        "grace",
                        "feat/pr-dock",
                        8,
                        2,
                        "2026-12-18T09:00:00Z",
                        "2026-12-19T00:10:00Z",
                        [check("build", "IN_PROGRESS")],
                    ),
                ]
            elif state_filter == "closed":
                rows = [
                    row(
                        19,
                        "Retired idea",
                        "CLOSED",
                        False,
                        "linus",
                        "feat/old",
                        3,
                        9,
                        "2026-12-16T10:00:00Z",
                        "2026-12-17T10:00:00Z",
                        [check("build", "FAILURE")],
                    )
                ]
        elif repo == "acme/beta":
            if state_filter == "open":
                rows = [
                    row(
                        30,
                        "Failing checks",
                        "OPEN",
                        False,
                        "ada",
                        "fix/ci",
                        55,
                        3,
                        "2026-12-18T11:00:00Z",
                        "2026-12-19T00:40:00Z",
                        [check("build", "FAILURE")],
                    )
                ]
            elif state_filter == "closed":
                rows = [
                    row(
                        100 + i,
                        "Closed %d" % (100 + i),
                        "CLOSED",
                        False,
                        "ada",
                        "chore/old-%d" % i,
                        i,
                        0,
                        "2026-12-10T00:%02d:00Z" % i,
                        "2026-12-10T01:%02d:00Z" % i,
                        [],
                    )
                    for i in range(1, 28)
                ]
            elif state_filter == "merged":
                rows = [
                    row(
                        28,
                        "Merged work",
                        "MERGED",
                        False,
                        "grace",
                        "feat/merged",
                        20,
                        4,
                        "2026-12-18T08:00:00Z",
                        "2026-12-19T00:50:00Z",
                        [check("lint", "SUCCESS")],
                    )
                ]
        print(json.dumps(rows))
        sys.exit(0)
    if command == "create":
        if "--draft" not in args:
            sys.stderr.write("refusing a non-draft pull request\n")
            sys.exit(1)
        for forbidden in ("merge", "ready", "approve", "review", "auto-merge"):
            if any(forbidden in arg for arg in args[2:]):
                sys.stderr.write("refusing forbidden flag %s\n" % forbidden)
                sys.exit(1)
        repo = opt("--repo", "acme/demo")
        print("https://github.com/%s/pull/12" % repo)
        sys.exit(0)
    if command == "comment":
        number = args[2] if len(args) > 2 else "0"
        repo = opt("--repo", "acme/demo")
        print("https://github.com/%s/pull/%s#issuecomment-99" % (repo, number))
        sys.exit(0)
    if command == "edit":
        sys.exit(0)
elif args and args[0] == "api":
    if len(args) > 1 and args[1].startswith("repos/") and "/comments" in args[1]:
        print(
            json.dumps(
                [
                    {
                        "id": 1,
                        "user": {"login": "ada"},
                        "body": "older issue note",
                        "created_at": "2026-12-17T10:00:00Z",
                    },
                    {
                        "id": 2,
                        "user": {"login": "grace"},
                        "body": "newest issue note",
                        "created_at": "2026-12-17T12:00:00Z",
                    },
                ]
            )
        )
        sys.exit(0)
    if len(args) > 1 and args[1] == "graphql":
        print(
            json.dumps(
                {
                    "data": {
                        "repository": {
                            "pullRequest": {
                                "reviewThreads": {
                                    "nodes": [
                                        {
                                            "isResolved": False,
                                            "comments": {
                                                "nodes": [
                                                    {
                                                        "id": "PRRC_1",
                                                        "author": {"login": "linus"},
                                                        "body": "inline note",
                                                        "path": "src/lib.rs",
                                                        "line": 42,
                                                        "createdAt": "2026-12-17T11:00:00Z",
                                                    }
                                                ]
                                            },
                                        },
                                        {
                                            "isResolved": True,
                                            "comments": {
                                                "nodes": [
                                                    {
                                                        "id": "PRRC_2",
                                                        "author": {"login": "ada"},
                                                        "body": "resolved inline",
                                                        "path": "src/lib.rs",
                                                        "line": None,
                                                        "originalLine": 7,
                                                        "createdAt": "2026-12-17T09:00:00Z",
                                                    }
                                                ]
                                            },
                                        },
                                    ]
                                }
                            }
                        }
                    }
                }
            )
        )
        sys.exit(0)

sys.stderr.write("unexpected gh " + " ".join(args) + "\n")
sys.exit(2)
