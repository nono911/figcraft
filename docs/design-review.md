# Review a design against local main

This macOS Studio workflow starts with a managed React design that has shared components. Use the same build on every team member’s Mac. Keep a local checkout on the developer’s computer. The designer and PM only need their shared design copies.

## First connection

1. Have the developer host the project in **Share**. Invite the designer with **Can edit** and the PM with **Can comment**. In an unshared project, the local editor can link a checkout.
2. In **Developer Mode**, select a linked frame and open **Review design changes**. Choose a trusted Git checkout with a local main branch. Confirm **Link local main**.
3. Choose a shared definition used by the frame and enter the relative path to the matching JSX or TSX component. Confirm **Map and share production previews**. Repeat for other components. Mapping expects the same exported name and compatible literal JSX. FigCraft’s annotated component format is the primary target.
4. Keep the project open as the active document. Studio checks local main about every ten seconds while idle. A merge on GitHub becomes visible when the developer’s local main advances. Studio performs no background fetch, checkout or pull.

Linking stores a private template beside the app’s Designs directory. The team receives a manifest and rendered PNG references for mapped artboards. For a supported **Keep Code** decision, the manifest also carries the two visual values, the shared field and the affected board names. The checkout path, Git files, worktrees and review advice stay local. Shared drafts and frozen design inputs still travel through Share. Check that the rendered content is suitable for everyone on the team.

## Reviewing a handoff

- The designer chooses **Ready for Dev** on a frame and saves. Later draft edits stay separate. To submit them, choose **Ready for Dev** again. The developer sees an in-app notification.
- The developer opens **Review design changes**, chooses the mapped component and selects **Compare approved design with main**. Inspect the last agreed literal, submitted value, current code, affected artboards and risk. Optional **Ask Codex** sends aggregate counts to a read-only model with tools disabled. It provides advice only.
- Use the comment field for requests that need discussion. Review changes to bindings, forms, navigation, conditional content, raw page dependencies and unsupported layouts manually. Only individually selected, validated visual literals can be staged.
- **Approve selection and prepare worktree** creates a separate Git branch and worktree. Compare the selected board’s before, proposed and pixel-difference images. Expand **Code diff** to read the complete staged patch. No scripts run automatically when a design is marked ready.
- **Run trusted project checks** executes the available npm build, typecheck, lint and test scripts in the worktree. Project scripts run with local user permissions. Use only trusted repositories. The worktree needs self-contained dependencies and Git ignore rules for generated files. Missing checks or a failed check block publication.
- With the GitHub CLI available and authenticated, review the destination and confirm **Create pull request**. Studio verifies the reviewed branch, diff, GitHub origin and remote main before publication. Merges, deployments and cleanup of review branches and worktrees remain manual. A failed push or PR may leave a local commit or remote branch. Check Git before retrying.

## When both sides change the same field

The developer hosting the active document gets a **Conflict** notification when a mapped component has different changes to the same field in local main and a submitted design. The notice names the component and counts the affected artboards. Select any affected frame in Developer Mode and click **Review conflict** to open the submitted frame. The control stays visible after the notification disappears.

A **Draft conflict** means the current draft has an overlap that the submitted version does not cover. The designer can keep editing. Submit the updated frame as **Ready for Dev** before reviewing that value. A draft alone cannot authorize a repository edit.

For a supported text or style value, compare the last sync, submitted design and current main. Choose one action per field.

- **Keep Design** selects the submitted value for review.
- **Keep Code** leaves the current code in place. This field cannot be staged.
- **Resolve manually** lets you enter a replacement value. Choose **Apply resolution** to validate it and review the proposal.

All three choices preserve the editable draft, its submitted snapshot and local main. **Reopen conflict** clears the choice. A new decision invalidates the previous approval. A different handoff or local main requires fresh review. The developer must separately approve selected changes to prepare a worktree. Production previews follow local main after the merge. When the merged file matches the reviewed proposal, Studio blocks the old submission from reverting a manual resolution. Submit an updated design to propose a new change. Structural edits, bindings and interaction logic still require review in code.

## Responding as a designer

When the developer chooses **Keep Code** for a supported text or style conflict, editors see **Production has changed** in Design mode after the team syncs. Compare the submitted value with production and check how many artboards use the component. Open the bell in the tab bar and choose **Production updates** to return later. You can also select an affected frame and choose **Review production updates** in its status menu.

Click the component name in **Production updates**. **Compare** opens the affected field on the canvas with the current design on the left and the last synced production image on the right. Pan or zoom either side to move both together. Drag the divider to resize the panes or double-click it to center them. With the divider focused, use Left and Right to resize or Home to center.

- The fit icon switches between **Fit artboard** and **Fit changes**. After a manual pan or zoom it returns to the highlighted field.
- **All** shows pairs across all affected pages. Click a pair to inspect it. Use the page menu or the previous and next arrows to move between artboards.
- Choose **Design** or **Production** to inspect one side on its original page. Use the split icon to return to **Compare**.

**Show changes** (eye) is on when Compare opens. Switch it off to see both images without marks. The counter shows changes on this artboard, or the total in the overview. **Previous change** and **Next change** zoom to one difference at a time, crossing artboards and pages. The counter then shows the current change across all affected artboards. Hover a highlight or the selected counter for details. The separate artboard arrows still move by whole artboards.

- Red minus and green plus mark removed and added text ranges or visibility changes. Common text stays clear. Orange marks a style change, blue a position change. A moved group counts once when its children move with it.
- Purple marks unexplained differences between rendered images. Pixel checks run off the UI thread on the affected previews only. They skip the measured regions, including shifted glyphs in edited text, and suppress small colour variations and isolated specks. Fine details may disappear at preview resolution. Nearby differences can merge. Up to 32 residual regions are shown per image pair.
- The semantic comparison covers the reviewed field and visible layout effects of projecting it onto the draft. Other changes in the synced image are visual evidence only. A mark does not expand what **Update Design** applies.

Production highlights estimate the position by applying the reviewed value to an isolated rendering of the draft. Other layout changes in production can shift the highlight. Previewing leaves the draft untouched. Press **Esc** to return to the original page, selection and zoom. A decision applies to the shared field across all affected pages, even when viewing a single frame.

- **Update Design** changes the shared field in the working draft. The normal design sync carries the edit to teammates. Other edits and the frozen Ready for Dev copy stay intact.
- **Keep Draft** dismisses the suggestion on this device. It leaves the shared draft unchanged. Open the bell later and click **Update Design** directly on a kept item.
- **Undo** in the same window reverses your decision. After an update it restores the prior field value and syncs that edit. If you updated a kept draft, Undo returns it to **Draft kept**. After keeping the draft it reopens the choice.

**History on this device** lists the last 100 decisions in this project, newest first. It includes the time, action, component, field and affected artboard count. It stays on this device when you restart Studio or clear regular notifications. Decisions made before history was available can still show a current status. Expired entries are read-only.

A newer change to the same field or its structure blocks replacement. Compare the current draft before making another edit. Undo is available while the offer is current. Reopening the conflict, replacing the handoff, unlinking or advancing local main withdraws the offer after sync. Offline editors see the last synced state. Commenters and viewers cannot apply updates.

## Viewing production changes

Select a mapped frame, open its status menu and choose **View production**. Editors in Design mode can place a separate reference image beside the draft. This leaves the editable draft untouched. Guests retain the last synced preview while the host is offline.

The preview projects supported visual values from local main into the design template captured at link time. It does not run the production app or reproduce backend data, runtime behavior, arbitrary React expressions or unrelated page changes. Incompatible component changes pause synchronization and retain the last complete preview. Reconnect to refresh the template after structural changes. Disconnecting stops updates and keeps previous snapshots and worktrees.
