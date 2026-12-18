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
