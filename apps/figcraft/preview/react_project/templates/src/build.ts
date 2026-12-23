import { cpSync, mkdirSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { dirname, isAbsolute, join, relative, resolve, sep } from "node:path";
import { createElement, Fragment, isValidElement, type ReactNode } from "react";
import { pages } from "./pageIndex";

interface Manifest {
  version: number;
  pages: string[];
  originalFiles: string[];
}

interface RenderProps {
  children?: ReactNode;
  [key: string]: unknown;
}

const voidTags = new Set("area base br col embed hr img input link meta param source track wbr".split(" "));

function escapeText(value: string): string {
  return value.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;");
}

function renderTemplate(node: ReactNode, rawText = false): string {
  if (node === null || node === undefined || typeof node === "boolean") {
    return "";
  }
  if (typeof node === "string" || typeof node === "number") {
    return rawText ? String(node) : escapeText(String(node));
  }
  if (Array.isArray(node)) {
    return node.map(child => renderTemplate(child, rawText)).join("");
  }
  if (!isValidElement<RenderProps>(node)) {
    throw new Error("Unsupported React node in an exported template");
  }
  if (node.type === Fragment) {
    return renderTemplate(node.props.children, rawText);
  }
  if (typeof node.type === "function") {
    return renderTemplate((node.type as (props: RenderProps) => ReactNode)(node.props), rawText);
  }
  if (typeof node.type !== "string") {
    throw new Error("The export requires a functional template component");
  }
  const { children, ...attributes } = node.props;
  const serialized = Object.entries(attributes).map(([name, value]) => {
    if (value === undefined || value === null) return "";
    if (typeof value !== "string") {
      throw new Error(`Attribute ${name} on ${node.type} must be a template string`);
    }
    return ` ${name}="${escapeText(value).replaceAll('"', "&quot;")}"`;
  }).join("");
  const tag = node.type;
  return voidTags.has(tag)
    ? `<${tag}${serialized}>`
    : `<${tag}${serialized}>${renderTemplate(children, tag === "style")}</${tag}>`;
}

function within(directory: string, file: string): string {
  const path = resolve(directory, file);
  const rel = relative(directory, path);
  if (!rel || isAbsolute(file) || isAbsolute(rel) || rel === ".." || rel.startsWith(`..${sep}`)) {
    throw new Error("Invalid project file path");
  }
  return path;
}

function build(): void {
  const root = resolve(__dirname, "..");
  const manifest: Manifest = JSON.parse(readFileSync(join(root, ".figcraft-react.json"), "utf8"));
  if (manifest.version !== 1 || new Set(manifest.pages).size !== pages.length ||
      pages.some(([file]) => !manifest.pages.includes(file))) {
    throw new Error("Page index does not match the React project manifest");
  }
  const pending = join(root, ".build", "static");
  const dist = join(root, "dist");
  rmSync(pending, { recursive: true, force: true });
  mkdirSync(pending, { recursive: true });
  for (const file of manifest.originalFiles) {
    const target = within(pending, file);
    mkdirSync(dirname(target), { recursive: true });
    cpSync(within(root, file), target);
  }
  const styles = readFileSync(join(root, "src/styles/tokens.css"), "utf8");
  const canvas = /(<x-dc\b[^>]*>\s*<helmet\b[^>]*>[\s\S]*?<\/helmet>)[\s\S]*?<\/x-dc>/;
  for (const [file, Board] of pages) {
    const shell = readFileSync(within(root, file), "utf8");
    if (!canvas.test(shell) || !shell.includes("</head>")) {
      throw new Error(`Missing export shell in ${file}`);
    }
    const tree = renderTemplate(createElement(Board));
    const compiled = shell
      .replace(canvas, (_match, prefix: string) => `${prefix}${tree}</x-dc>`)
      .replace("</head>", () => `<style data-fc-react-styles>\n${styles}</style>\n</head>`);
    writeFileSync(within(pending, file), compiled, "utf8");
  }
  rmSync(dist, { recursive: true, force: true });
  renameSync(pending, dist);
  console.log(`Built ${pages.length} React pages into dist/`);
}

build();
