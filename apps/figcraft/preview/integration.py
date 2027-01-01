"""Local Dev Mode bridge. No listening port, project-defined commands or MCP routes."""
import fcntl
import json
import os
from pathlib import Path
import re
import secrets
import sys
import tempfile

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
import integration_draft as draft_updates
import integration_git as git
import integration_preview as view
import integration_review as review
from integration_agent import advise
from integration_preview import COMPONENT_FILE, COMPONENTS, SHEET, digest, atomic
from preview import Sources


def encoded(value):
    return json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":")).encode()


def approved(files, board, key):
    if not isinstance(key, str) or not re.fullmatch("[0-9a-f]{64}", key):
        raise ValueError("Mark this board Ready for Dev first")
    prefix = f".figcraft-ready/{key}/"
    raw = files.read_regular(prefix + "handoff.json")
    if digest(raw) != key:
        raise ValueError("Handoff was modified")
    index = json.loads(raw)
    required = {board, files.react.path(board), COMPONENT_FILE, COMPONENTS, SHEET}
    if index["board"] != board or set(index["files"]) != required:
        raise ValueError("Ready snapshot does not belong to this board")
    items = {path: files.read_regular(prefix + path) for path in required}
    if any(digest(data) != index["files"][path] for path, data in items.items()):
        raise ValueError("Ready source has changed. Request a new handoff.")
    return items


def private(root):
    base = root.parent.parent / "Integrations"
    folder = base / digest(os.fsencode(root))
    for path in (base, folder):
        if path.is_symlink():
            raise ValueError("Invalid private directory")
        path.mkdir(exist_ok=True, mode=0o700)
    return folder


def link(files, folder, repo):
    path = Path(repo).resolve(strict=True)
    if (not Path(repo).is_absolute() or path in [files.root, *files.root.parents]
            or files.root in path.parents or folder.parent in [path, *path.parents]):
        raise ValueError("Select a separate trusted checkout")
    sha = git.main(path)
    template = files.read_regular(COMPONENT_FILE).decode()
    usage = view.usage(files, template)
    shell = Path(tempfile.mkdtemp(dir=folder)) / "template"
    view.freeze(files, shell)
    atomic(shell.parent / "shared.txt", template.encode())
    return dict(repo=str(path), source=files.read_regular(".figcraft-code-preview-id").decode(),
                shell=str(shell), mappings={}, usage=usage, sha=sha, images={})


def sources(state, sha):
    paths = {}
    for item in state["mappings"].values():
        path = item["path"]
        if path not in paths:
            paths[path] = git.read(state["repo"], sha, path)
    return {name: paths[item["path"]] for name, item in state["mappings"].items()}


def template(state):
    return (Path(state["shell"]).parent / "shared.txt").read_text()


def refresh(files, state, sha, code):
    projected = view.projection(template(state), code)
    folder = files.root / view.MIRROR
    current = state["images"]
    # Hash dependency closures so an unrelated commit never repaints every board.
    from preview import CoverSync
    hashes = CoverSync().definitions(projected.encode())
    changes = {n for n in code if state.get("hashes", {}).get(n) != hashes[n]}
    boards = {b for name in code for b in state["usage"][name]}
    pending = {b for n in changes for b in state["usage"][n]}
    pending |= boards - current.keys()
    images = {n: key for n, key in current.items() if n in boards}
    if pending:
        images.update(view.render(Path(state["shell"]), projected, pending, folder))
    if git.main(state["repo"]) != sha:
        raise ValueError("Main moved during preview. Refresh again.")
    updates = offers(state)
    if images != current or state.get("published", []) != updates or (images and not (folder / "manifest.json").exists()):
        view.publish(folder, current, images, updates)
        state["published"] = updates
    state.update(sha=sha, images=images, hashes=hashes)


def offers(state):
    return [row for mapping in state["mappings"].values()
            for saved in mapping.get("resolutions", {}).values()
            for row in saved.get("offers", {}).values()]


def publish_choices(files, state, watch):
    # Only the two display values and the field locator go to the team.
    # Withdraw superseded handoffs even when no PNG has changed.
    for item in state["mappings"].values():
        for board, saved in item.get("resolutions", {}).items():
            if watch is not None and watch.get(board) != saved.get("ready"):
                saved.pop("offers", None)
    updates = offers(state)
    if updates == state.get("published", []):
        return False
    view.publish(files.root / view.MIRROR, state["images"], state["images"], updates)
    state["published"] = updates
    return True


def record_offer(item, name, board, key, scope, choices, decision, rows, design, reach):
    prior = item.get("resolutions", {}).get(board, {})
    notices = dict(prior.get("offers", {})) if scope == prior.get("scope") else {}
    changed = decision["id"]
    notices.pop(changed, None)
    if decision["choice"] == "code":
        row = next(r for r in rows if r["id"] == changed)
        if review.can_update(design, name, row["field"], row["design"], row["code"]):
            notices[changed] = dict(id=secrets.token_hex(32), board=board, component=name,
                                    ready=key, reach=reach, **{k: row[k] for k in
                                    ("field", "label", "design", "code")})
    item.setdefault("resolutions", {})[board] = dict(scope=scope, choices=choices,
                                                      ready=key, offers=notices)


def public(state, board):
    names = [n for n, pages in state["usage"].items() if board in pages]
    return dict(linked=True, repo=state["repo"], sha=state["sha"], components=names,
                mappings={n: m["path"] for n, m in state["mappings"].items()},
                count=len(state["images"]))


def comparison(item, sha, name, board, key, design, current, reach):
    base = review.reconcile(item["base"], design, current, name)
    scope = digest(encoded([sha, name, board, key, item["path"], digest(base.encode())]))
    saved = item.get("resolutions", {}).get(board, {})
    choices = saved.get("choices", {}) if saved.get("scope") == scope else {}
    rows = review.analyze(base, design, current, name, len(reach), choices)
    # Once a manual compromise lands, the unchanged handoff still contains
    # the designer's original value. Do not offer that stale value as a new edit.
    accepted = item.get("accepted", {}).get(board, {})
    if accepted.get("ready") == key:
        for row in rows:
            if row["safe"] and [row["field"], row["code"]] in accepted["manual"]:
                row.update(safe=False, proposed=row["code"], merged=True,
                           reason="Manual resolution merged. Submit a new handoff to change it.")
    return base, scope, choices, rows


def scan(files, state, watch, code):
    """Inspect only mapped components. Unsubmitted drafts can warn, never authorize."""
    alerts = []
    if not state["mappings"]:
        return alerts
    draft = files.read_regular(COMPONENT_FILE).decode()
    snapshots = {}
    for name, item in state["mappings"].items():
        reach = state["usage"][name]
        submitted = set()
        for board in reach:
            key = watch.get(board)
            if not key:
                continue
            if board not in snapshots:
                snapshots[board] = approved(files, board, key)[COMPONENT_FILE].decode()
            design = snapshots[board]
            _, _, _, rows = comparison(item, state["sha"], name, board, key, design, code[name], reach)
            submitted.update((r["label"], r["design"], r["code"]) for r in rows)
            conflicts = [r["id"] for r in rows if r["conflict"]]
            if conflicts:
                alerts.append(dict(component=name, board=board, reach=reach, ids=conflicts, draft=False))
        rows = review.analyze(item["base"], draft, code[name], name, len(reach))
        conflicts = [r["id"] for r in rows if r["conflict"] and
                     (r["label"], r["design"], r["code"]) not in submitted]
        if conflicts:
            alerts.append(dict(component=name, board="", reach=reach, ids=conflicts, draft=True))
    return alerts


def resolve(rows, choices, decision):
    if not isinstance(decision, dict):
        raise ValueError("Choose one conflict to resolve")
    identifier, choice = decision.get("id"), decision.get("choice")
    row = next((r for r in rows if r["id"] == identifier), None)
    if not row:
        raise ValueError("Conflict expired. Review again.")
    updated = dict(choices)
    if choice == "reopen" and identifier in updated:
        del updated[identifier]
    elif row.get("resolvable") and row["conflict"] and choice in ("code", "design", "manual"):
        updated[identifier] = dict(choice=choice)
        if choice == "manual":
            updated[identifier]["value"] = decision.get("value")
    else:
        raise ValueError("This conflict requires a fresh review or a code edit.")
    return updated


def transaction(files, folder, req):
    db = folder / "link.json"
    op, board = req["op"], req.get("board", "")
    name = req.get("component", "")
    if op == "link":
        if db.exists():
            raise ValueError("Disconnect this design before linking another checkout")
        state = link(files, folder, req["repo"])
        atomic(db, encoded(state))
        return public(state, board)
    if not db.exists():
        if op in ("poll", "status"):
            return dict(linked=False)
        raise ValueError("Link a local repository first")
    state = json.loads(db.read_bytes())
    if state["source"] != files.read_regular(".figcraft-code-preview-id").decode():
        raise ValueError("The linked design was replaced")
    if op == "unlink":
        if state.get("published"):
            view.publish(files.root / view.MIRROR, state["images"], state["images"])
        db.unlink()
        return dict(linked=False)
    repo, mappings = state["repo"], state["mappings"]
    sha = git.main(repo)
    changed = sha != state["sha"]
    code = None
    if op == "map":
        if board not in state["usage"].get(name, []):
            raise ValueError("Choose a component used by this board")
        path = req["path"]
        if (not re.fullmatch(r"[a-zA-Z0-9_@()\[\]. /-]+\.(tsx|jsx)", path)
                or any(part.startswith(".") for part in path.split("/"))):
            raise ValueError("Choose a relative React component path")
        if name in mappings:
            raise ValueError("Remove the old mapping first")
        mappings[name] = dict(path=path, base=git.read(repo, sha, path))
    if op == "unmap":
        mappings.pop(name)
    if changed or op in ("map", "unmap", "refresh"):
        code = sources(state, sha)
        if changed:
            for component, mapping in mappings.items():
                mapping.pop("resolutions", None)
                candidate = mapping.get("candidate")
                submission = mapping.get("submission")
                if candidate is not None:
                    mapping["base"] = review.reconcile(mapping["base"], candidate,
                                                        code[component], component)
                if submission and digest(code[component].encode()) == submission["source"]:
                    mapping.setdefault("accepted", {})[submission["board"]] = submission
                    mapping.pop("submission")
                    mapping.pop("candidate", None)
        refresh(files, state, sha, code)
        if changed or op in ("map", "unmap"):
            state.pop("prepared", None)
        atomic(db, encoded(state))
    result = public(state, board)
    watch = req.get("watch", {})
    if op in ("status", "poll", "map", "unmap", "refresh"):
        if "watch" in req:
            result["conflicts"] = scan(files, state, watch, code or sources(state, sha))
            if publish_choices(files, state, watch):
                atomic(db, encoded(state))
        return result
    if name not in mappings or board not in state["usage"][name]:
        raise ValueError("Map this component before reviewing it")
    item = mappings[name]
    key = req.get("ready")
    handoff = approved(files, board, key)
    design = handoff[COMPONENT_FILE].decode()
    code = code or sources(state, sha)
    current = code[name]
    reach = state["usage"][name]
    base, scope, choices, rows = comparison(item, sha, name, board, key, design, current, reach)
    # The designer can change the surrounding page, bindings and styles as
    # well. Never make these disappear behind an empty selected-component diff.
    for path, data in sorted(handoff.items()):
        if path != COMPONENT_FILE and (Path(state["shell"]) / path).read_bytes() != data:
            rows.append(dict(id=digest(path.encode()), kind="structure", label=path,
                             risk="high", safe=False, conflict=False, code_only=False,
                             before="Linked template", design="Changed", code="Outside mapping",
                             reason="Plan and review this dependency separately. Check routes, forms, and behavior."))
    def review_token():
        return digest(encoded([scope, item.get("decision_revision", 0), rows]))

    token = review_token()
    if op != "review" and req.get("token") != token:
        raise ValueError("The handoff or main changed. Review again.")
    if op == "resolve":
        choices = resolve(rows, choices, req.get("decision"))
        # Validate before persisting. Rebuild the rows with the same safeguards
        # used by compare, including previously merged manual fields.
        record_offer(item, name, board, key, scope, choices, req["decision"], rows, design, reach)
        _, _, _, revised = comparison(item, sha, name, board, key, design, current, reach)
        rows = revised + rows[len(revised):]
        if git.main(repo) != sha:
            raise ValueError("Main changed. Review again.")
        item["decision_revision"] = item.get("decision_revision", 0) + 1
        state.pop("prepared", None)
        token = review_token()
    result.update(rows=rows, token=token, reach=reach)
    save = item["base"] != base or op == "resolve"
    item["base"] = base
    if "watch" in req:
        result["conflicts"] = scan(files, state, watch, code)
    if save:
        publish_choices(files, state, req.get("watch"))
        atomic(db, encoded(state))
    pending = state.get("prepared", {})
    if op == "advise":
        result["advice"] = advise(rows, len(reach))
    elif op == "prepare":
        if any(r.get("merged") and r["id"] in req["ids"] for r in rows):
            raise ValueError("Submit a new handoff to replace a merged resolution")
        new = review.apply(base, design, current, name, req["ids"], choices)
        candidate = review.apply(base, design, current, name, req["ids"], choices, onto_base=True)
        projected = view.projection(template(state), {**code, name: new})
        visual = view.compare(Path(state["shell"]), projected, board, files.root / view.MIRROR,
                              state["images"][board], digest(new.encode()))
        pending = git.prepare(repo, sha, {item["path"]: new}, folder / "worktrees")
        item["candidate"] = candidate
        manual = [[r["field"], r["proposed"]] for r in rows
                  if r.get("resolution") == "manual" and r["id"] in req["ids"]]
        manual.extend([r["field"], r["code"]] for r in rows if r.get("merged"))
        item["submission"] = dict(board=board, ready=key, manual=manual, source=digest(new.encode()))
        pending.update(token=token, visual=visual, ids=req["ids"])
        state["prepared"] = pending
        atomic(db, encoded(state))
    elif op in ("checks", "publish"):
        if pending.get("token") != token or pending.get("branch") != req.get("branch") or not pending:
            raise ValueError("Review the prepared branch again")
        if op == "checks":
            pending.pop("checks", None)
            atomic(db, encoded(state))
            git.checks(repo, pending)
        else:
            if req.get("confirm") != pending["branch"] or pending.get("pr"):
                raise ValueError("Confirm the branch to create one pull request")
            pending["pr"] = git.publish(repo, pending, req["confirm"])
        atomic(db, encoded(state))
    elif op not in ("review", "resolve"):
        raise ValueError("Unsupported integration action")
    if pending.get("token") == token:
        result["prepared"] = {k: v for k, v in pending.items() if k in
                              ("branch", "diff", "path", "visual", "ids", "checks", "pr", "origin")}
    return result


def run(req):
    root = Path(req["root"])
    if (not root.is_absolute() or root.resolve() != root or root.parent.name != "Designs"
            or root.joinpath("Project.figcraft").is_symlink()
            or not root.joinpath("Project.figcraft").is_file()
            or any((p / ".git").exists() for p in (root, *root.parents))):
        raise ValueError("Open a managed design outside Git")
    if req["op"] == "draft_preview":
        from integration_bounds import preview
        return preview(root, req, approved)
    folder = private(root)
    with (folder / "lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        files = Sources(str(root))
        try:
            if not files.react or not files.react.unified:
                raise ValueError("This review needs a linked React design with shared components")
            if req["op"] == "draft_choice":
                return draft_updates.respond(files, folder, req, approved)
            return transaction(files, folder, req)
        finally:
            files.close()


if __name__ == "__main__":
    os.umask(0o077)
    try:
        print(json.dumps(run(json.load(sys.stdin))))
    except (KeyError, TypeError, OSError, ValueError, RuntimeError) as exc:
        print(json.dumps({"error": str(exc)[:500]}))
