"""Designer responses to host-published visual values. No repository access."""
import json
import re
import time

import integration_review as review
from integration_preview import COMPONENT_FILE, MIRROR, atomic, digest
from unified_files import commit


def entry(files, request):
    raw = files.read_regular(MIRROR + "/manifest.json")
    if len(raw) > 1 << 20:
        raise ValueError("Production notice exceeds the size limit")
    manifest = json.loads(raw)
    identifier = request.get("id")
    if manifest["version"] != 1 or not isinstance(identifier, str) or not re.fullmatch("[0-9a-f]{64}", identifier):
        raise ValueError("Invalid production notice")
    rows = [row for row in manifest.get("updates", []) if row["id"] == identifier]
    if len(rows) != 1 or rows[0]["ready"] != request.get("ready") or rows[0] != request.get("expected", rows[0]):
        raise ValueError("Production or the handoff changed. Review the latest update.")
    row = rows[0]
    if (row["board"] not in row["reach"] or not set(row["reach"]) <= manifest["boards"].keys()
            or not set(row["reach"]) <= set(files.boards)):
        raise ValueError("Production update belongs to a different design")
    return row


class Draft:
    """Recheck the exact offer under the existing atomic source writer's lock."""
    def __init__(self, files, request):
        self.files = files
        self.request = request

    def snapshot(self):
        return None, None, entry(self.files, self.request)


def respond(files, folder, req, approved):
    row = entry(files, req)
    frozen = approved(files, row["board"], row["ready"])[COMPONENT_FILE].decode()
    path = folder / "draft.json"
    if path.is_symlink():
        raise ValueError("Invalid response file")
    data = json.loads(path.read_bytes()) if path.exists() else {}
    identifier = row["id"]
    action = req["choice"]
    previous = data.get(identifier, "pending")
    # A legacy pending request cannot replace a newer keep.
    if req.get("previous", previous if action == "undo" else "pending") != previous:
        raise ValueError("Review the latest decision before responding.")
    history = data.pop("_history", [])
    from_kept = set(data.pop("_from_kept", []))
    if action == "update" and previous in ("pending", "kept"):
        status = "updated"
    elif action == "keep" and previous == "pending":
        status = "kept"
    elif action == "undo" and previous in ("updated", "kept"):
        status = "kept" if previous == "updated" and identifier in from_kept else "pending"
    else:
        raise ValueError("This decision changed. Check the current draft.")

    # Keep undo information even after the event leaves the recent history.
    data.pop(identifier, None)
    from_kept.discard(identifier)
    if status != "pending":
        data[identifier] = status
    if status == "updated" and previous == "kept":
        from_kept.add(identifier)
    data = dict(list(data.items())[-1024:])
    data["_from_kept"] = sorted(from_kept.intersection(data))
    history.append(dict(id=identifier, component=row["component"], label=row["label"],
                        choice=action, status=status, at=int(time.time()), count=len(row["reach"])))
    data["_history"] = history[-100:]
    payload = json.dumps(data).encode()
    change = action == "update" or (action == "undo" and previous == "updated")
    if change:
        current = files.read_regular(COMPONENT_FILE).decode()
        result = review.update_draft(frozen, current, row["component"], row["field"],
                                     row["design"], row["code"], undo=action == "undo")
        commit(Draft(files, req), [(COMPONENT_FILE, current, result)], row)
    # Local receipts are outside the shared tree. A new offer has a new id.
    try:
        atomic(path, payload)
    except OSError:
        if change:
            commit(Draft(files, req), [(COMPONENT_FILE, result, current)], row)
        raise
    return dict(id=identifier, status=status, changed=change)
