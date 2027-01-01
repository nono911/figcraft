# Point at a layer and request an edit

The macOS Design toolbar has one **Comment** button. Start a new comment with **C**. Click a layer, then tick **Send to Agents** to request an edit. The blue **@Agents** label identifies the recipient. You can switch back to the team before sending without losing your text. Switching recipients alone sends nothing.

## Request a draft edit

1. For a shortcut, point at a layer and press **Shift+C**. **Option+Shift+C** starts an agent request from anywhere on the design canvas. When a file has team comments, **Shift+C** over blank space still toggles pins.
2. Follow the red outline and click the layer. In agent mode, **Tab** cycles through its parents before you click.
3. Type a specific request or use **+** for suggestions. Press **Enter** or the arrow to send. **Shift+Enter** inserts a new line. **Esc** closes the request before applying.
4. If the layer appears more than once, specify the scope in your request or choose **Only here** or **All** with the count when asked. For example, “ปรับขนาดตัวอักษรเป็น 32 px ทุกหน้าที่ใช้คอมโพเนนต์นี้” requests a shared change.
5. Check the before and after preview. Use **Change scope** to adjust how many places the edit affects or **Edit request** to change the instruction. **Detach and apply** means the local copy will stop receiving shared edits.
6. **Apply** writes the draft. Use **Undo** in the open popover to revert or **Keep** to finish. Changing tools or documents closes the popover. Undo stops if the draft has changed since the edit.

## What can change

Native layers and managed React Design copies support literal text and basic appearance changes where editable. These include solid colors, dimensions, typography, opacity and corner radius. Native shared edits update matching instances in the document while preserving the main component. In React, a shared edit updates the component definition. A local edit inside a shared component can detach the instance, as indicated in the popover. The preview shows the selected occurrence. Check other layouts if you choose a shared edit.

Open the editable Design canvas and close any review window first. A production checkout, a read-only preview and a project opened directly from Git are outside this workflow. React rendering uses Studio's local preview runtime.

## Which agent receives the request?

Choose a provider and model in the **Agent** tab. Hover over **@Agents** to check your selection or click it to open connection settings. Studio uses the selection when you send. Changing models while a request runs affects the next request. A failed request stays with the chosen provider. You can change the connection and send the draft again.

Claude Code and Codex use your existing CLI login. **Default model** lets the selected CLI choose its usual model. Studio also supports OpenCode 2.2.6 or newer within the 2.x series on supported systems with isolated settings, plus OpenAI-compatible Chat Completions and Anthropic Messages connections from the Agent tab. OpenCode may retain a session in its local data directory. Administrator configurations that prevent isolation can block a request.

Studio sends the instruction, layer label, selected text and editable style metadata. Only send content you can share with the model. Studio renders the images locally. The planner returns property values and has no editing tools. Studio checks the selected target and draft revision before writing.
