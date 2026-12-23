"use strict";

// Run with node test_repo_ast.cjs /absolute/path/to/typescript.js.
const assert = require("node:assert/strict");
const { run } = require("./repo_ast.cjs");
const ts = require(process.argv[2]);

const files = {
  "src/App.tsx": `"use client";
import { Button as Action } from "./Button";
import styles from "@/App.module.css";
export default function App() {
  const label = "Dynamic";
  return (
    <>
      <main className="grid md:grid-cols-2">
        <Action variant="primary" size="small" onClick={() => alert(label)}>One</Action>
        <Action variant="primary" size="small">Two</Action>
        <h1 className={styles.heading}>{label}</h1>
        <span style={{ color: "red", marginTop: 12, opacity: 0.5 }}>Status</span>
        <div><p>First</p><p>Second</p></div>
        <div className={label} {...{title: "Dynamic"}} />
        {label && <p>{label}</p>}
      </main>
    </>
  );
}`,
  "src/Button.tsx": `import type { ReactNode } from "react";
type Props = { variant: "primary" | "secondary"; size: "small" | "large"; children: ReactNode; onClick?: () => void };
export function Button({ variant, size, children, onClick }: Props) {
  return <button data-variant={variant} data-size={size} onClick={onClick}>{children}</button>;
}`,
  "src/Card.tsx": `export default function Card() { return <article><p>Card</p></article>; }`,
  "src/App.module.css": `.heading {
  font-size: 24px;
  color: rgb(10, 20, 30);
}
@media (min-width: 700px) { .heading { font-size: 26px; } }`,
};

const analysis = run({ files });
assert.equal(analysis.ok, true);
const find = predicate => {
  const found = analysis.nodes.find(predicate);
  assert.ok(found);
  return found;
};
const execute = (node, action) => {
  const result = run({ files, action: { id: node.id, ...action } });
  assert.equal(result.ok, true);
  return result;
};

assert.deepEqual(run({ files }).nodes, analysis.nodes);
const first = find(n => n.component === "Action" && n.text === "One");
const second = find(n => n.component === "Action" && n.text === "Two");
assert.equal(first.tag, "button");
assert.equal(first.instance, true);
assert.equal(first.canDuplicate, false);
assert.equal(first.canDelete, false);
assert.equal(first.canText, true);
assert.notEqual(first.id, second.id);
assert.deepEqual(first.propOptions.variant, ["primary", "secondary"]);
assert.throws(() => run({ files, action: { kind: "prop", id: first.id, name: "variant", value: "unknown" } }), /declared options/);
assert.match(analysis.instrumented["src/App.tsx"], new RegExp('data-fc-instance="' + first.id + '"'));
assert.match(analysis.instrumented["src/Button.tsx"], /data-fc-repo="\d+" data-fc-instance=\{__fcPreviewInstance\}/);
assert.equal(files["src/App.tsx"].includes("data-fc-instance"), false);
for (const [name, source] of Object.entries(analysis.instrumented)) {
  assert.equal(ts.createSourceFile(name, source, ts.ScriptTarget.Latest, true, ts.ScriptKind.TSX).parseDiagnostics.length, 0);
}

const prop = execute(first, { kind: "prop", name: "variant", value: "secondary" });
assert.match(prop.text, /<Action variant="secondary" size="small" onClick=/);
assert.match(prop.text, /<Action variant="primary" size="small">Two/);
assert.equal(prop.selected, first.id);
const text = execute(first, { kind: "text", value: "Changed <&>" });
assert.match(text.text, />Changed &lt;&amp;&gt;<\/Action>/);
assert.match(text.text, /onClick=\{\(\) => alert\(label\)\}/);

const span = find(n => n.text === "Status");
assert.equal(span.style["margin-top"], "12px");
assert.equal(span.style.opacity, "0.5");
const style = execute(span, { kind: "style", values: { "font-size": "14px", color: "#111" } });
assert.match(style.text, /color: "#111", marginTop: 12, opacity: 0\.5, fontSize: "14px"/);
const removed = execute(span, { kind: "style", values: { "margin-top": null } });
assert.match(removed.text, /style=\{\{ color: "red", opacity: 0\.5 \}\}/);
const title = find(n => n.tag === "h1");
assert.equal(title.canText, false);
assert.equal(title.module.selector, ".heading");
const changedRule = execute(title, { kind: "module", values: { "font-size": "30px", "font-weight": "700" } });
assert.equal(changedRule.file, "src/App.module.css");
assert.match(changedRule.text, /font-size: 30px/);
assert.match(changedRule.text, /font-weight: 700/);
assert.match(changedRule.text, /font-size: 26px/);
assert.throws(() => run({ files, action: { kind: "text", id: title.id, value: "Override" } }), /dynamic/);

const main = find(n => n.tag === "main");
const classes = execute(main, { kind: "class", value: "grid md:grid-cols-3 lg:gap-4" });
assert.match(classes.text, /className="grid md:grid-cols-3 lg:gap-4"/);
const spread = find(n => n.reason?.includes("Spread"));
assert.throws(() => run({ files, action: { id: spread.id, kind: "class", value: "new" } }), /dynamic/);
const inserted = execute(main, { kind: "insert", name: "Card", source: "src/Card.tsx", position: "inside" });
assert.match(inserted.text, /import Card from "\.\/Card"/);
assert.match(inserted.text, /<Card \/>/);
const insertedAnalysis = run({ files: { ...files, [inserted.file]: inserted.text } });
assert.equal(insertedAnalysis.nodes.find(n => n.id === inserted.selected).component, "Card");
assert.match(insertedAnalysis.instrumented["src/Card.tsx"], /data-fc-instance=\{__fcPreviewInstance\?\.\[/);
assert.ok(inserted.text.startsWith('"use client";'));
assert.throws(() => run({ files, action: { kind: "insert", id: main.id, name: "Button", source: "src/Button.tsx" } }), /requires/);

const p1 = find(n => n.text === "First");
const p2 = find(n => n.text === "Second");
const moved = execute(p1, { kind: "move", target: p2.id, position: "after" });
assert.match(moved.text, /<p>Second<\/p><p>First<\/p>/);
const duplicate = execute(p1, { kind: "duplicate" });
assert.match(duplicate.text, /<p>First<\/p><p>First<\/p>/);
assert.doesNotMatch(execute(p1, { kind: "delete" }).text, /<p>First<\/p>/);
const dynamic = find(n => n.reason?.includes("Repeated"));
assert.equal(dynamic.canMove, false);
assert.equal(dynamic.canText, false);
assert.throws(() => run({ files, action: { id: dynamic.id, kind: "duplicate" } }), /dynamic/);
const whitespace = run({ files: { "src/Text.tsx": "export const Text = () => <p>  spaced text  </p>;" } });
assert.equal(whitespace.nodes[0].text, "  spaced text  ");

console.log("Repository AST editing tests passed.");

// Batch geometry and structure, including stable selection after changing the
// number or source order of JSX elements.
const design = {
  "src/Design.tsx": `import { Chip } from "./Chip";
export function Design() {
  return <main>
    <section style={{ display: "flex" }}>
      <div style={{ width: "80px", height: "40px" }}>Alpha</div>
      <div>Beta</div>
      <div id="unique">Unique</div>
      <Chip variant="primary">Chip</Chip>
    </section>
    <aside />
  </main>;
}`,
  "src/Chip.tsx": `export function Chip({variant,children}: {variant:"primary"|"secondary",children:import("react").ReactNode}) { return <button data-variant={variant}>{children}</button>; }`,
  "src/Badge.tsx": `export function Badge({variant,children}: {variant:"primary"|"secondary",children:import("react").ReactNode}) { return <button data-variant={variant}>{children}</button>; }
export function Narrow({variant,children}: {variant:"secondary",children:import("react").ReactNode}) { return <button data-variant={variant}>{children}</button>; }`,
  "src/Target.tsx": `export function Target() { return <main><aside /></main>; }`,
};
const index = run({ files: design });
const by = (data, text) => data.nodes.find(n => n.text === text && n.source === "src/Design.tsx");
const alpha = by(index, "Alpha"), beta = by(index, "Beta"), unique = by(index, "Unique"), chip = by(index, "Chip");
const section = index.nodes.find(n => n.source === "src/Design.tsx" && n.tag === "section");
const aside = index.nodes.find(n => n.source === "src/Design.tsx" && n.tag === "aside");
const destination = index.nodes.find(n => n.source === "src/Target.tsx" && n.tag === "aside");
function actionAt(source, id, action) { return run({ files: source, action: { id, ...action } }); }
function apply(result, source = design) { return { ...source, [result.file]: result.text }; }
function selectedText(result) { return result.selection.map(id => result.index.nodes.find(n => n.id === id)?.text); }
assert.equal(alpha.canLayout, true);
const geometry = actionAt(design, beta.id, { kind: "styles", ids: [beta.id, alpha.id], edits: [
  { id: section.id, values: { position: "relative", display: "block" } },
  { id: alpha.id, values: { position: "absolute", left: "10px", top: "20px", width: "25%", height: null } },
  { id: beta.id, values: { position: "absolute", left: "120px", top: "20px", width: "fit-content", "aspect-ratio": "2 / 1", "flex-basis": "auto", "box-sizing": "border-box", "z-index": "2", filter: "blur(1px)", "backdrop-filter": "blur(3px)", "grid-template-columns": "repeat(2,minmax(0, 1fr))", color: "var(--token)" } },
] });
assert.deepEqual(selectedText(geometry), ["Alpha", "Beta"]);
assert.equal(geometry.index.nodes.find(n => n.id === geometry.selected).text, "Beta");
assert.equal(by(geometry.index, "Alpha").style.width, "25%");
assert.equal(by(geometry.index, "Alpha").style.height, undefined);
assert.equal(by(geometry.index, "Beta").style["grid-template-columns"], "repeat(2,minmax(0, 1fr))");
assert.equal(by(geometry.index, "Beta").style.color, "var(--token)");
assert.equal(geometry.index.nodes.find(n => n.id === section.id).style.position, "relative");
assert.throws(() => actionAt(design, alpha.id, { kind: "styles", edits: [{ id: alpha.id, values: { width: "1px" } }, { id: destination.id, values: { width: "10px" } }] }), /protected/);
assert.throws(() => actionAt(design, alpha.id, { kind: "styles", edits: [{ id: alpha.id, values: { width: "1px; color:red" } }] }), /Invalid CSS/);
const multi = { ids: [beta.id, alpha.id] };
const batchMove = actionAt(design, beta.id, { kind: "move", ...multi, target: aside.id, position: "inside" });
assert.deepEqual(selectedText(batchMove), ["Alpha", "Beta"]);
assert.equal(batchMove.index.nodes.find(n => n.id === batchMove.selected).text, "Beta");
const newParent = batchMove.index.nodes.find(n => n.id === batchMove.index.nodes.find(n => n.id === batchMove.selected).parent);
assert.equal(newParent.tag, "aside");
assert.doesNotMatch(batchMove.text.slice(0, batchMove.text.indexOf("</section>")), /Alpha|Beta/);
const duplicateBatch = actionAt(design, alpha.id, { kind: "duplicate", ...multi });
assert.deepEqual(selectedText(duplicateBatch), ["Alpha", "Beta"]);
assert.equal(duplicateBatch.index.nodes.filter(n => n.text === "Alpha").length, 2);
assert.throws(() => actionAt(design, unique.id, { kind: "duplicate" }), /unique/);
const deleted = actionAt(design, beta.id, { kind: "delete", ...multi });
assert.doesNotMatch(deleted.text, /Alpha|Beta/);
assert.equal(deleted.selected, section.id);
assert.throws(() => actionAt(design, section.id, { kind: "delete", ids: [section.id, alpha.id] }), /descendant/);
assert.throws(() => actionAt(design, alpha.id, { kind: "group", ids: [alpha.id, unique.id] }), /contiguous/);
const grouped = actionAt(design, beta.id, { kind: "group", ...multi });
const group = grouped.index.nodes.find(n => n.id === grouped.selected);
assert.equal(group.canUngroup, true);
assert.equal(by(grouped.index, "Alpha").parent, group.id);
assert.equal(by(grouped.index, "Beta").parent, group.id);
const ungrouped = actionAt(apply(grouped), group.id, { kind: "ungroup" });
assert.equal(ungrouped.text, design["src/Design.tsx"]);
assert.deepEqual(selectedText(ungrouped), ["Alpha", "Beta"]);
assert.throws(() => actionAt(design, unique.id, { kind: "ungroup" }), /protected attributes/);
const styledUngroup = actionAt(design, section.id, { kind: "ungroup" });
assert.doesNotMatch(styledUngroup.text, /<section/);
assert.match(styledUngroup.text, /<Chip variant="primary">Chip<\/Chip>/);
const wrapped = actionAt(design, alpha.id, { kind: "wrap", tag: "article" });
assert.equal(wrapped.index.nodes.find(n => n.id === wrapped.selected).tag, "article");
const pasted = actionAt(design, alpha.id, { kind: "paste", ...multi, target: destination.id, position: "inside" });
assert.equal(pasted.file, "src/Target.tsx");
assert.deepEqual(selectedText(pasted), ["Alpha", "Beta"]);
assert.equal(pasted.selection.length, 2);
assert.throws(() => actionAt(design, chip.id, { kind: "paste", target: destination.id, position: "inside" }), /unavailable/);
const extracted = actionAt(design, beta.id, { kind: "extract", ...multi, name: "Summary" });
assert.match(extracted.text, /export function Summary\(\)/);
assert.equal(extracted.index.nodes.find(n => n.id === extracted.selected).component, "Summary");
assert.ok(extracted.index.library.find(x => x.name === "Summary" && x.canInsert && x.canSwap));
assert.match(extracted.text, /return \(<div><div style=/);
const extractedAside = extracted.index.nodes.find(n => n.source === "src/Design.tsx" && n.tag === "aside");
const installed = actionAt(apply(extracted), extractedAside.id, { kind: "insert", source: "src/Design.tsx", name: "Summary" });
assert.equal(installed.index.nodes.find(n => n.id === installed.selected).component, "Summary");
assert.equal(installed.index.nodes.filter(n => n.component === "Summary").length, 2);
assert.throws(() => actionAt(design, alpha.id, { kind: "extract", name: "Chip" }), /unused/);
const slotExtracted = actionAt(design, section.id, { kind: "extract", name: "Row", slot: true });
const row = slotExtracted.index.nodes.find(n => n.id === slotExtracted.selected);
assert.equal(row.component, "Row");
assert.equal(row.slot, true);
assert.equal(row.canInsert, true);
assert.match(slotExtracted.text, /export function Row\(\{ children: __fcSlotChildren = null \}/);
assert.match(slotExtracted.text, /<section style=\{\{ display: "flex" \}\}>\{__fcSlotChildren\}<\/section>/);
assert.equal(slotExtracted.index.nodes.find(n => n.text === "Alpha").parent, row.id);
assert.ok(slotExtracted.index.library.some(x => x.name === "Row" && x.slot && x.canInsert));
for (const [name, source] of Object.entries(slotExtracted.index.instrumented)) {
  assert.equal(ts.createSourceFile(name, source, ts.ScriptTarget.Latest, true, ts.ScriptKind.TSX).parseDiagnostics.length, 0);
}
const swapped = actionAt(design, chip.id, { kind: "swap", source: "src/Badge.tsx", name: "Badge" });
assert.match(swapped.text, /<Badge variant="primary">Chip<\/Badge>/);
assert.match(swapped.text, /import \{ Badge \} from "\.\/Badge"/);
assert.equal(swapped.index.nodes.find(n => n.id === swapped.selected).component, "Badge");
assert.throws(() => actionAt(design, chip.id, { kind: "swap", source: "src/Badge.tsx", name: "Narrow" }), /does not accept/);

// A shadowed component or CSS module binding must not acquire metadata from
// the unrelated imported definition. New components use an available alias.
const shadowedFiles = {
  ...design,
  "src/Shadow.tsx": `import { Chip } from "./Chip";
import styles from "./App.module.css";
export function Shadow({Chip,styles}: any) { return <main><Chip variant="primary">Shadow</Chip><div className={styles.heading}>Local</div></main>; }`,
  "src/App.module.css": `.heading { color: red; }`,
};
const shadows = run({ files: shadowedFiles });
const shadow = shadows.nodes.find(n => n.text === "Shadow");
assert.equal(shadow.instance, false);
assert.equal(shadow.componentSource, null);
assert.equal(shadow.canExtract, false);
const local = shadows.nodes.find(n => n.text === "Local");
assert.equal(local.canModule, false);
assert.equal(local.canLayout, false);
assert.throws(() => actionAt(shadowedFiles, local.id, { kind: "extract", name: "NewRow" }), /protected/);
const protectedFiles = { "src/Protected.tsx": `export function Protected() { return <main><div>{[1,2].map(i => <span style={{width: "10px"}}>Repeat</span>)}</div><div onClick={() => {}}>Click</div></main>; }` };
const protectedIndex = run({ files: protectedFiles });
const repeat = protectedIndex.nodes.find(n => n.text === "Repeat");
const click = protectedIndex.nodes.find(n => n.text === "Click");
assert.equal(repeat.canLayout, false);
assert.equal(click.canExtract, false);
assert.throws(() => actionAt(protectedFiles, repeat.id, { kind: "styles", edits: [{ id: repeat.id, values: { width: "20px" } }] }), /protected/);
assert.throws(() => actionAt(protectedFiles, click.id, { kind: "extract", name: "Clickable" }), /protected/);
console.log("Repository AST layout, batch, and component tests passed.");

const wrapperFiles = {
  "src/Page.tsx": `import { Card, Button, Styled } from "./Widgets";
export function Page() {
  const handleClick = () => alert("clicked");
  return <main><Card /><Button onClick={handleClick}>Click me</Button><Button key="stable" onClick={handleClick}>Keyed</Button><Styled /></main>;
}`,
  "src/Widgets.tsx": `export function Card() { return <article>Card body</article>; }
export function Button({onClick,children}: {onClick: () => void, children: import("react").ReactNode}) { return <button onClick={onClick}>{children}</button>; }
export function Styled({style}: {style?: import("react").CSSProperties}) { return <div style={style}>Styled body</div>; }`,
};
const wrapperIndex = run({ files: wrapperFiles });
const card = wrapperIndex.nodes.find(n => n.component === "Card"), button = wrapperIndex.nodes.find(n => n.text === "Click me"), keyed = wrapperIndex.nodes.find(n => n.text === "Keyed"), native = wrapperIndex.nodes.find(n => n.component === "Styled");
const parent = wrapperIndex.nodes.find(n => n.tag === "main");
assert.equal(card.canLayout, true);
assert.equal(button.canLayout, true);
assert.equal(button.canMove, false);
assert.equal(keyed.canLayout, false);
assert.equal(native.canStyle, true);
const reposition = actionAt(wrapperFiles, button.id, { kind: "styles", ids: [card.id, button.id], edits: [
  { id: parent.id, values: { position: "relative" } },
  { id: card.id, values: { position: "absolute", left: "20px", top: "30px", width: "120px" } },
  { id: button.id, values: { position: "absolute", left: "20px", top: "160px" } },
] });
assert.match(reposition.text, /<div style=\{\{[^}]*\}\}><Card \/><\/div>/);
assert.match(reposition.text, /<span style=\{\{[^}]*\}\}><Button onClick=\{handleClick\}>Click me<\/Button><\/span>/);
assert.match(reposition.text, /<Button key="stable" onClick=\{handleClick\}>Keyed<\/Button>/);
assert.equal(reposition.index.nodes.find(n => n.id === reposition.selected).tag, "span");
assert.deepEqual(reposition.selection.map(id => reposition.index.nodes.find(n => n.id === id).tag), ["div", "span"]);
const nativeReposition = actionAt(wrapperFiles, native.id, { kind: "styles", edits: [{ id: native.id, values: { position: "absolute", width: "45%" } }] });
assert.match(nativeReposition.text, /<Styled style=\{\{ position: "absolute", width: "45%" \}\} \/>/);
assert.equal(nativeReposition.index.nodes.find(n => n.id === nativeReposition.selected).component, "Styled");
assert.throws(() => actionAt(wrapperFiles, keyed.id, { kind: "styles", edits: [{ id: keyed.id, values: { width: "20px" } }] }), /protected/);
console.log("Repository AST component layout tests passed.");

// Route modules may own reusable private components without introducing
// prohibited named route exports. They can be inserted only in their file.
const routeFiles = {
  "src/app/page.tsx": `export default function Page() { return <main><div>From route</div><aside /></main>; }`,
  "src/Other.tsx": `export function Other() { return <main><section /></main>; }`,
};
const routeIndex = run({ files: routeFiles });
const routeDiv = routeIndex.nodes.find(n => n.text === "From route");
const routeExtraction = actionAt(routeFiles, routeDiv.id, { kind: "extract", name: "RouteCard" });
assert.match(routeExtraction.text, /\nfunction RouteCard\(/);
assert.doesNotMatch(routeExtraction.text, /export function RouteCard/);
const libraryEntry = routeExtraction.index.library.find(x => x.name === "RouteCard");
assert.equal(libraryEntry.localOnly, true);
assert.equal(libraryEntry.canInsert, true);
const routeAside = routeExtraction.index.nodes.find(n => n.tag === "aside");
const routeInsert = actionAt(apply(routeExtraction, routeFiles), routeAside.id, { kind: "insert", source: "src/app/page.tsx", name: "RouteCard" });
assert.equal(routeInsert.index.nodes.find(n => n.id === routeInsert.selected).component, "RouteCard");
const otherSection = routeExtraction.index.nodes.find(n => n.tag === "section");
assert.throws(() => actionAt(apply(routeExtraction, routeFiles), otherSection.id, { kind: "insert", source: "src/app/page.tsx", name: "RouteCard" }), /private/);
const signature = source => run({ files: { "src/Hot.tsx": source } }).hotSignatures["src/Hot.tsx"];
assert.equal(signature(`export function Hot() { return <p>Before</p>; }`), signature(`export function Hot() { return <p style={{color: "red"}}>After</p>; }`));
assert.notEqual(signature(`export function Hot() { return <p>{1+2}</p>; }`), signature(`export function Hot() { return <p>{2+3}</p>; }`));
assert.notEqual(signature(`export function Hot() { return <p>Before</p>; }`), signature(`export function Hot() { return <p className="new">After</p>; }`));
assert.notEqual(signature(`export function Hot() { const value = 1; return <p>Before</p>; }`), signature(`export function Hot() { const value = 2; return <p>After</p>; }`));
console.log("Repository AST route and hot refresh tests passed.");
