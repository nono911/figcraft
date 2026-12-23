"use strict";

// The TypeScript compiler is supplied by the preview runtime. This helper only
// parses strings and returns range edits; it never loads project modules.
const ts = require(process.argv[2]);
const path = require("node:path").posix;
const readline = require("node:readline");
const { createHash } = require("node:crypto");

const SOURCE_MARKER = "data-fc-repo";
const INSTANCE_MARKER = "data-fc-instance";
const VOID = new Set("area base br col embed hr img input link meta param source track wbr".split(" "));
const PROTECTED = new Set("html head body script style iframe object embed noscript title meta link base".split(" "));
const CONTAINERS = new Set("div section article main aside header footer nav li figure figcaption fieldset blockquote td th".split(" "));
const PHRASING = new Set("a abbr b button canvas cite code em i img input label mark s select small span strong sub sup svg textarea time u".split(" "));
const FLOW_WRAPPER_ROOTS = new Set("div section article main aside header footer nav figure figcaption fieldset blockquote p h1 h2 h3 h4 h5 h6 ul ol dl form".split(" "));
const PHRASING_PARENTS = new Set("p span strong em i b small label code mark cite sub sup s u abbr time h1 h2 h3 h4 h5 h6".split(" "));
const UNITLESS = new Set("animationIterationCount aspectRatio borderImageOutset borderImageSlice borderImageWidth boxFlex boxFlexGroup boxOrdinalGroup columnCount columns fillOpacity flex flexGrow flexPositive flexShrink flexNegative flexOrder floodOpacity fontWeight gridArea gridRow gridRowEnd gridRowSpan gridRowStart gridColumn gridColumnEnd gridColumnSpan gridColumnStart lineClamp lineHeight opacity order orphans scale stopOpacity strokeDasharray strokeDashoffset strokeMiterlimit strokeOpacity strokeWidth tabSize widows zIndex zoom".split(" "));

function fail(message) { throw new Error(message); }
function own(obj, name) { return Object.hasOwn(obj, name); }
function jsx(node) { return ts.isJsxElement(node) || ts.isJsxSelfClosingElement(node); }
function open(node) { return ts.isJsxElement(node) ? node.openingElement : node; }
function peel(node) {
  while (node && (ts.isParenthesizedExpression(node) || ts.isAsExpression(node) || ts.isSatisfiesExpression(node))) node = node.expression;
  return node;
}
function literal(node) {
  node = peel(node);
  if (!node) return null;
  if (ts.isStringLiteral(node) || ts.isNoSubstitutionTemplateLiteral(node)) return node.text;
  if (ts.isNumericLiteral(node)) return node.text;
  if (ts.isPrefixUnaryExpression(node) && node.operator === ts.SyntaxKind.MinusToken && ts.isNumericLiteral(node.operand)) return "-" + node.operand.text;
  if (node.kind === ts.SyntaxKind.TrueKeyword) return "true";
  if (node.kind === ts.SyntaxKind.FalseKeyword) return "false";
  return null;
}
function stringLiteral(node) {
  node = peel(node);
  return node && (ts.isStringLiteral(node) || ts.isNoSubstitutionTemplateLiteral(node)) ? node.text : null;
}
function decode(text) {
  const names = { amp: "&", lt: "<", gt: ">", quot: "\"", apos: "'", nbsp: "\u00a0" };
  return text.replace(/&(#x[0-9a-fA-F]+|#[0-9]+|amp|lt|gt|quot|apos|nbsp);/g, (raw, entity) => {
    if (entity[0] !== "#") return names[entity];
    const n = entity[1] === "x" ? parseInt(entity.slice(2), 16) : Number(entity.slice(1));
    return n <= 0x10ffff ? String.fromCodePoint(n) : raw;
  });
}
function jsxText(text) {
  const lines = text.split(/\r\n|\r|\n/);
  if (lines.length === 1) return decode(text);
  return decode(lines.map((line, i) => {
    if (i > 0) line = line.replace(/^[ \t]+/, "");
    if (i < lines.length - 1) line = line.replace(/[ \t]+$/, "");
    return line;
  }).filter(Boolean).join(" "));
}
function staticText(node) {
  if (!ts.isJsxElement(node)) return null;
  let result = "";
  for (const child of node.children) {
    if (ts.isJsxText(child)) result += jsxText(child.text);
    else if (ts.isJsxExpression(child) && stringLiteral(child.expression) !== null) result += stringLiteral(child.expression);
    else return null;
  }
  return result;
}
function attrValue(attr) {
  if (!attr.initializer) return "true";
  if (ts.isStringLiteral(attr.initializer)) return decode(attr.initializer.text);
  if (ts.isJsxExpression(attr.initializer)) return literal(attr.initializer.expression);
  return null;
}
function kebab(name) {
  if (name.startsWith("--")) return name;
  return name.replace(/[A-Z]/g, c => "-" + c.toLowerCase()).replace(/^ms-/, "-ms-");
}
function camel(name) {
  if (name.startsWith("--")) return name;
  return name.replace(/^-ms-/, "ms-").replace(/-([a-z])/g, (_, c) => c.toUpperCase());
}
function propertyName(node) {
  return ts.isIdentifier(node) || ts.isStringLiteral(node) ? node.text : null;
}
function styleInfo(attr) {
  if (!attr) return { values: {}, properties: new Map(), object: null };
  const object = attr.initializer && ts.isJsxExpression(attr.initializer) && peel(attr.initializer.expression);
  if (!object || !ts.isObjectLiteralExpression(object)) return null;
  const values = Object.create(null), properties = new Map();
  for (const prop of object.properties) {
    if (!ts.isPropertyAssignment(prop)) return null;
    const name = propertyName(prop.name);
    const value = literal(prop.initializer);
    if (name === null || value === null) return null;
    const key = kebab(name);
    if (properties.has(key)) return null;
    const expression = peel(prop.initializer);
    const numeric = ts.isNumericLiteral(expression) || ts.isPrefixUnaryExpression(expression);
    const unitless = UNITLESS.has(name.replace(/^(Webkit|Moz|ms|O)(?=[A-Z])/, "").replace(/^[A-Z]/, c => c.toLowerCase()));
    values[key] = numeric && Number(value) !== 0 && !unitless && !name.startsWith("--") ? value + "px" : value;
    properties.set(key, prop);
  }
  return { values, properties, object };
}
function hash(value) {
  let result = 2166136261;
  for (let i = 0; i < value.length; i++) result = Math.imul(result ^ value.charCodeAt(i), 16777619);
  return (result >>> 0) & 0x7fffffff;
}
function edit(text, changes) {
  let last = text.length;
  const chunks = [];
  for (const change of [...changes].sort((a, b) => b.start - a.start || b.end - a.end)) {
    if (change.start < 0 || change.end > last || change.start > change.end) fail("Overlapping source edits");
    chunks.push(text.slice(change.end, last), change.value);
    last = change.start;
  }
  chunks.push(text.slice(0, last));
  return chunks.reverse().join("");
}
function replace(node, value) { return { start: node.getStart(), end: node.getEnd(), value }; }
function insert(at, value) { return { start: at, end: at, value }; }
function parse(file, text) {
  const kind = file.endsWith(".tsx") ? ts.ScriptKind.TSX : file.endsWith(".jsx") ? ts.ScriptKind.JSX : file.endsWith(".js") ? ts.ScriptKind.JSX : ts.ScriptKind.TS;
  return ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true, kind);
}
function hasModifier(node, kind) { return node.modifiers?.some(modifier => modifier.kind === kind); }
// Next App Router route modules restrict named exports. Pages Router entries
// are also kept private so generated components cannot become route exports.
function routeEntryFile(file) {
  return /^(?:src\/)?app\/(?:.*\/)?(?:page|layout|template|loading|error|global-error|not-found|default|route)\.[jt]sx?$/.test(file.fileName) || /^(?:src\/)?pages\//.test(file.fileName);
}
function localOnlyComponent(definition) {
  return !!definition && !definition.exported && routeEntryFile(definition.file) && !!directRoot(definition);
}
function componentName(name) { return /^[A-Z][\w$]*$/.test(name); }
function returnsRoot(fn) {
  if (!fn.body) return null;
  if (!ts.isBlock(fn.body)) return jsx(peel(fn.body)) ? peel(fn.body) : null;
  const returns = [];
  function visit(node) {
    if (node !== fn.body && ts.isFunctionLike(node)) return;
    if (ts.isReturnStatement(node)) returns.push(node);
    ts.forEachChild(node, visit);
  }
  visit(fn.body);
  if (returns.length !== 1 || returns[0].parent !== fn.body) return null;
  const root = peel(returns[0].expression);
  return root && jsx(root) ? root : null;
}
function directRoot(def) { return def?.root && /^[a-z]/.test(open(def.root).tagName.getText()) && !open(def.root).tagName.getText().includes("."); }
function relativeCandidates(file, specifier) {
  if (!specifier.startsWith(".") && !specifier.startsWith("@/")) return [];
  const base = specifier.startsWith("@/") ? path.join("src", specifier.slice(2)) : path.normalize(path.join(path.dirname(file), specifier));
  return [base, ...[".tsx", ".jsx", ".ts", ".js", ".css"].map(ext => base + ext), ...[".tsx", ".jsx", ".ts", ".js"].map(ext => path.join(base, "index" + ext))];
}
function resolve(files, file, specifier) { return relativeCandidates(file, specifier).find(candidate => own(files, candidate)) || null; }
function getDefinitions(file) {
  const definitions = new Map();
  function add(name, fn, statement, defaultExport, exported) {
    if (!componentName(name) || !fn.body) return;
    let containsJsx = false;
    function visit(node) { if (jsx(node) || ts.isJsxFragment(node)) containsJsx = true; else ts.forEachChild(node, visit); }
    visit(fn.body);
    if (!containsJsx) return;
    definitions.set(name, { name, fn, root: returnsRoot(fn), file, exported, defaultExport });
  }
  for (const statement of file.statements) {
    const exported = !!hasModifier(statement, ts.SyntaxKind.ExportKeyword);
    const defaultExport = !!hasModifier(statement, ts.SyntaxKind.DefaultKeyword);
    if (ts.isFunctionDeclaration(statement)) {
      const base = path.basename(file.fileName).replace(/\.[^.]+$/, "");
      const name = statement.name?.text || base[0]?.toUpperCase() + base.slice(1);
      add(name, statement, statement, defaultExport, exported);
    } else if (ts.isVariableStatement(statement)) {
      for (const declaration of statement.declarationList.declarations) {
        if (!ts.isIdentifier(declaration.name)) continue;
        const fn = peel(declaration.initializer);
        if (fn && (ts.isArrowFunction(fn) || ts.isFunctionExpression(fn))) add(declaration.name.text, fn, statement, false, exported);
      }
    } else if (ts.isExportAssignment(statement) && !statement.isExportEquals) {
      const fn = peel(statement.expression);
      if (ts.isIdentifier(fn) && definitions.has(fn.text)) {
        const def = definitions.get(fn.text);
        def.exported = def.defaultExport = true;
      } else if (ts.isArrowFunction(fn) || ts.isFunctionExpression(fn)) {
        const base = path.basename(file.fileName).replace(/\.[^.]+$/, "");
        add(base[0]?.toUpperCase() + base.slice(1), fn, statement, true, true);
      }
    } else if (ts.isExportDeclaration(statement) && !statement.moduleSpecifier && statement.exportClause && ts.isNamedExports(statement.exportClause)) {
      for (const member of statement.exportClause.elements) {
        const name = member.propertyName?.text || member.name.text;
        if (definitions.has(name) && (member.name.text === name || member.name.text === "default")) {
          const def = definitions.get(name);
          def.exported = true;
          def.defaultExport ||= member.name.text === "default";
        }
      }
    }
  }
  return definitions;
}
function importsOf(files, file) {
  const result = new Map();
  for (const stmt of file.statements) {
    if (!ts.isImportDeclaration(stmt) || !ts.isStringLiteral(stmt.moduleSpecifier)) continue;
    const source = resolve(files, file.fileName, stmt.moduleSpecifier.text);
    const clause = stmt.importClause;
    if (!source || !clause || clause.isTypeOnly) continue;
    if (clause.name) result.set(clause.name.text, { source, imported: "default" });
    const bindings = clause.namedBindings;
    if (bindings && ts.isNamedImports(bindings)) {
      for (const element of bindings.elements) if (!element.isTypeOnly) result.set(element.name.text, { source, imported: element.propertyName?.text || element.name.text });
    } else if (bindings && ts.isNamespaceImport(bindings)) result.set(bindings.name.text, { source, imported: "*" });
  }
  return result;
}
// The compiler binder provides lexical identity without resolving or loading project
// dependencies. In particular, a locally shadowed import must never acquire the
// metadata, marker or CSS rule of a different declaration.
function checkerFor(state, file) {
  if (!state.checkers.has(file.fileName)) {
    const options = { noLib: true, noResolve: true, allowJs: true, jsx: ts.JsxEmit.Preserve };
    const host = {
      getSourceFile: name => name === file.fileName ? file : undefined,
      getDefaultLibFileName: () => "lib.d.ts", writeFile: () => {},
      getCurrentDirectory: () => "", getCanonicalFileName: name => name,
      useCaseSensitiveFileNames: () => true, getNewLine: () => "\n",
      fileExists: name => name === file.fileName,
      readFile: name => name === file.fileName ? file.text : undefined,
    };
    state.checkers.set(file.fileName, ts.createProgram([file.fileName], options, host).getTypeChecker());
  }
  return state.checkers.get(file.fileName);
}
function valueBinding(state, file, name, location) {
  return checkerFor(state, file).resolveName(name, location, ts.SymbolFlags.Value | ts.SymbolFlags.Alias, false);
}
function moduleBinding(symbol, file) {
  return !!symbol?.declarations?.length && symbol.declarations.every(declaration => {
    let current = declaration;
    if (ts.isImportSpecifier(current) || ts.isNamespaceImport(current)) {
      while (current.parent && !ts.isImportDeclaration(current)) current = current.parent;
    } else if (ts.isImportClause(current)) current = current.parent;
    else if (ts.isVariableDeclaration(current)) current = current.parent.parent;
    return current.parent === file;
  });
}
function definitionBinding(state, def, location) {
  const binding = valueBinding(state, def.file, def.name, location);
  return binding?.declarations?.some(decl => decl === def.fn || ts.isVariableDeclaration(decl) && peel(decl.initializer) === def.fn);
}
function instanceDefinition(state, file, tag, location) {
  const local = state.definitions.get(file.fileName);
  if (local.has(tag)) {
    const def = local.get(tag);
    return !location || definitionBinding(state, def, location) ? def : null;
  }
  const [name, member, extra] = tag.split(".");
  const imported = state.imports.get(file.fileName).get(name);
  if (!imported || extra || (member && imported.imported !== "*")) return null;
  if (location && !moduleBinding(valueBinding(state, file, name, location), file)) return null;
  const definitions = state.definitions.get(imported.source);
  if (!definitions) return null;
  return [...definitions.values()].find(def => def.exported && ((imported.imported === "default" && !member && def.defaultExport) || (def.name === (member || imported.imported) && !def.defaultExport))) || null;
}
function declaredProps(def) {
  const props = new Map();
  const first = def?.fn.parameters[0];
  if (!first) return props;
  if (ts.isObjectBindingPattern(first.name)) {
    for (const element of first.name.elements) if (!element.dotDotDotToken) {
      const name = propertyName(element.propertyName || element.name);
      if (name) props.set(name, { required: !element.initializer, options: null });
    }
  }
  let type = first.type;
  if (type && ts.isTypeReferenceNode(type) && ts.isIdentifier(type.typeName)) {
    const declaration = def.file.statements.find(s => (ts.isTypeAliasDeclaration(s) || ts.isInterfaceDeclaration(s)) && s.name.text === type.typeName.text);
    type = declaration && ts.isTypeAliasDeclaration(declaration) ? declaration.type : declaration;
  }
  if (type && (ts.isTypeLiteralNode(type) || ts.isInterfaceDeclaration(type))) {
    for (const member of type.members) {
      if (!member.name || !ts.isPropertySignature(member)) continue;
      const name = propertyName(member.name);
      if (!name) continue;
      const types = member.type && ts.isUnionTypeNode(member.type) ? member.type.types : member.type ? [member.type] : [];
      const options = types.map(t => ts.isLiteralTypeNode(t) ? stringLiteral(t.literal) : null);
      const binding = props.get(name);
      props.set(name, { required: !member.questionToken && (!binding || binding.required), options: options.length && options.every(option => option !== null) ? options : null, types });
    }
  }
  return props;
}
// An explicit direct children expression is a supported component slot. Typed
// declarations alone do not prove that the component renders its children.
function childrenSlot(def) {
  if (!directRoot(def) || !ts.isJsxElement(def.root) || VOID.has(open(def.root).tagName.getText()) || PROTECTED.has(open(def.root).tagName.getText())) return false;
  const first = def.fn.parameters[0];
  if (!first || !declaredProps(def).has("children")) return false;
  let expressionName;
  if (ts.isObjectBindingPattern(first.name)) {
    const binding = first.name.elements.find(element => propertyName(element.propertyName || element.name) === "children");
    if (binding && ts.isIdentifier(binding.name)) expressionName = binding.name.text;
  } else if (ts.isIdentifier(first.name)) expressionName = first.name.text + ".children";
  if (!expressionName || def.root.children.filter(child => ts.isJsxExpression(child) && peel(child.expression)?.getText() === expressionName).length !== 1) return false;
  // A once-rendered slot must not also be consumed elsewhere in the component.
  let uses = 0;
  function visit(node) {
    if ((ts.isIdentifier(node) || ts.isPropertyAccessExpression(node)) && node.getText() === expressionName) uses++;
    ts.forEachChild(node, visit);
  }
  visit(def.fn.body);
  return uses === 1;
}
function forwardedStyle(def) {
  if (!directRoot(def) || !declaredProps(def).has("style")) return false;
  const attrs = open(def.root).attributes.properties;
  if (attrs.some(ts.isJsxSpreadAttribute)) return false;
  const style = attrs.filter(attr => attr.name.getText() === "style");
  const expression = style.length === 1 && style[0].initializer && ts.isJsxExpression(style[0].initializer) && peel(style[0].initializer.expression);
  const first = def.fn.parameters[0];
  if (!expression || !first) return false;
  if (ts.isIdentifier(first.name)) return expression.getText() === first.name.text + ".style";
  if (!ts.isObjectBindingPattern(first.name)) return false;
  const binding = first.name.elements.find(element => propertyName(element.propertyName || element.name) === "style");
  return !!binding && ts.isIdentifier(binding.name) && ts.isIdentifier(expression) && expression.text === binding.name.text;
}
function layoutWrapper(node, definition, parent, attrs, style, className, module) {
  if (!directRoot(definition) || !directChild(node) || !style || className === null && !module || ["key", "ref", "dangerouslySetInnerHTML", "children"].some(name => attrs.has(name))) return null;
  const tag = open(definition.root).tagName.getText();
  const rootAttributes = open(definition.root).attributes.properties;
  if (rootAttributes.some(ts.isJsxSpreadAttribute)) return null;
  const rootStyle = rootAttributes.find(attr => attr.name.getText() === "style");
  const rootValues = styleInfo(rootStyle)?.values;
  if (!rootValues || ["absolute", "fixed", "sticky"].includes(rootValues.position) || rootValues.display === "contents") return null;
  let container = node.parent;
  while (ts.isJsxFragment(container)) container = container.parent;
  let parentTag = null;
  if (jsx(container)) {
    if (parent?.node !== container) return null;
    if (!parent.intrinsic && !parent.info.canInsert) return null;
    parentTag = parent.info.tag;
    if (!CONTAINERS.has(parentTag) && !PHRASING_PARENTS.has(parentTag)) return null;
  }
  if (PHRASING.has(tag)) return "span";
  return FLOW_WRAPPER_ROOTS.has(tag) && (!parentTag || CONTAINERS.has(parentTag)) ? "div" : null;
}
function rootBridge(def) {
  if (!directRoot(def)) return null;
  const fn = def.fn;
  const first = fn.parameters[0];
  if (first?.dotDotDotToken || (first && !ts.isIdentifier(first.name) && !ts.isObjectBindingPattern(first.name))) return null;
  const root = open(def.root);
  if (root.attributes.properties.some(attr => ts.isJsxAttribute(attr) && attr.name.getText() === INSTANCE_MARKER)) return null;
  let name = "__fcPreviewInstance";
  while (def.file.text.includes(name)) name += "_";
  if (first && ts.isIdentifier(first.name)) {
    let safe = true;
    function check(node) {
      if (ts.isIdentifier(node) && node.text === first.name.text) {
        const parent = node.parent;
        if (!(ts.isPropertyAccessExpression(parent) && parent.expression === node) &&
            !(ts.isElementAccessExpression(parent) && parent.expression === node) &&
            !(ts.isJsxSpreadAttribute(parent) && parent.parent === root.attributes)) safe = false;
      }
      ts.forEachChild(node, check);
    }
    check(fn.body);
    if (!safe) return null;
    return { expression: `${first.name.text}?.[${JSON.stringify(INSTANCE_MARKER)}]`, change: null };
  }
  if (first) return { expression: name, change: insert(first.name.elements.pos, ` ${JSON.stringify(INSTANCE_MARKER)}: ${name}${first.name.elements.length ? ", " : " "}`) };
  return { expression: `${name}?.[${JSON.stringify(INSTANCE_MARKER)}]`, change: insert(fn.parameters.pos, name) };
}
function staticClass(attr) {
  if (!attr) return "";
  if (attr.initializer && ts.isStringLiteral(attr.initializer)) return decode(attr.initializer.text);
  if (attr.initializer && ts.isJsxExpression(attr.initializer)) return stringLiteral(attr.initializer.expression);
  return null;
}

// CSS modules are editable only for a unique, plain class rule at stylesheet
// top level. Comments, strings and parenthesized values cannot split rules.
function cssPieces(text, separators) {
  const pieces = [];
  let start = 0, quote = "", depth = 0;
  for (let i = 0; i < text.length; i++) {
    const ch = text[i];
    if (quote) {
      if (ch === "\\") i++;
      else if (ch === quote) quote = "";
    } else if (ch === "/" && text[i + 1] === "*") {
      const end = text.indexOf("*/", i + 2);
      if (end < 0) return null;
      i = end + 1;
    } else if (ch === "'" || ch === "\"") quote = ch;
    else if (ch === "(" || ch === "[") depth++;
    else if (ch === ")" || ch === "]") depth--;
    else if (!depth && separators.includes(ch)) {
      pieces.push({ start, end: i, text: text.slice(start, i), separator: ch });
      start = i + 1;
    }
    if (depth < 0) return null;
  }
  if (quote || depth) return null;
  pieces.push({ start, end: text.length, text: text.slice(start), separator: "" });
  return pieces;
}
function cssRule(text, selector) {
  const tokens = cssPieces(text, "{};");
  if (!tokens) return null;
  let depth = 0, block = null, found = null;
  for (const token of tokens) {
    if (token.separator === "{") {
      if (depth === 0 && token.text.replace(/\/\*[\s\S]*?\*\//g, "").trim() === selector) block = { start: token.end + 1 };
      depth++;
    } else if (token.separator === "}") {
      depth--;
      if (depth < 0) return null;
      if (!depth && block) {
        if (found) return null;
        found = { start: block.start, end: token.end };
        block = null;
      }
    }
  }
  if (depth || !found) return null;
  const pieces = cssPieces(text.slice(found.start, found.end), ";{}");
  if (!pieces || pieces.some(p => p.separator === "{" || p.separator === "}")) return null;
  const values = Object.create(null), declarations = new Map();
  for (const piece of pieces) {
    const stripped = piece.text.replace(/^(?:\s|\/\*[\s\S]*?\*\/)+/, "");
    if (!stripped.trim()) continue;
    const match = /^([\w-]+)\s*:\s*([\s\S]*?)\s*$/.exec(stripped);
    if (!match || declarations.has(match[1]) || match[2].includes("/*")) return null;
    const start = found.start + piece.start + piece.text.length - stripped.length;
    const valueStart = start + stripped.indexOf(":") + 1;
    values[match[1]] = match[2];
    declarations.set(match[1], { start, end: found.start + piece.end + (piece.separator ? 1 : 0), valueStart, valueEnd: start + stripped.trimEnd().length });
  }
  return { ...found, values, declarations };
}
function moduleInfo(state, file, attr) {
  const expr = attr?.initializer && ts.isJsxExpression(attr.initializer) && peel(attr.initializer.expression);
  if (!expr) return null;
  let name, receiver;
  if (ts.isPropertyAccessExpression(expr)) { name = expr.name.text; receiver = expr.expression; }
  else if (ts.isElementAccessExpression(expr)) { name = stringLiteral(expr.argumentExpression); receiver = expr.expression; }
  if (!name || !/^[\w-]+$/.test(name) || !receiver || !ts.isIdentifier(receiver)) return null;
  if (!moduleBinding(valueBinding(state, file, receiver.text, receiver), file)) return null;
  const imported = state.imports.get(file.fileName).get(receiver.text);
  if (!imported?.source.endsWith(".module.css") || !["default", "*"].includes(imported.imported)) return null;
  const selector = "." + name;
  const rule = cssRule(state.files[imported.source], selector);
  return rule && { source: imported.source, selector, rule };
}

function directChild(node) { return ts.isJsxElement(node.parent) && node.parent.children.includes(node) || ts.isJsxFragment(node.parent) && node.parent.children.includes(node); }
function treeRoot(node) {
  while (directChild(node)) node = node.parent;
  return node;
}
function dynamicContext(node) {
  const root = treeRoot(node);
  for (let parent = root.parent; parent && !ts.isFunctionLike(parent); parent = parent.parent) {
    if (ts.isJsxExpression(parent) || ts.isConditionalExpression(parent) || ts.isBinaryExpression(parent) || ts.isArrayLiteralExpression(parent)) return true;
  }
  // JSX supplied by a callback can render repeatedly from one source node.
  for (let parent = root.parent; parent; parent = parent.parent) {
    if (ts.isFunctionLike(parent) && (ts.isCallExpression(parent.parent) || ts.isArrayLiteralExpression(parent.parent))) return true;
  }
  return false;
}
function protectedNode(node) {
  for (let ancestor = node; ancestor; ancestor = ancestor.parent) {
    if (jsx(ancestor) && PROTECTED.has(open(ancestor).tagName.getText())) {
      const tag = open(ancestor).tagName.getText();
      if (ancestor === node || !["html", "body"].includes(tag)) return true;
    }
  }
  return false;
}
function containsNode(ancestor, child) { return child.getStart() >= ancestor.getStart() && child.end <= ancestor.end; }
function stableReferences(state, file, node, destination = null, crossFile = false) {
  let safe = true;
  function visit(child) {
    let names = [];
    if (jsx(child)) {
      const tag = open(child).tagName.getText();
      if (!/^[a-z]/.test(tag) || tag.includes(".")) names.push(tag.split(".")[0]);
    }
    if (ts.isJsxAttribute(child) && child.name.getText() === "className") {
      const expression = child.initializer && ts.isJsxExpression(child.initializer) && peel(child.initializer.expression);
      if (expression && (ts.isPropertyAccessExpression(expression) || ts.isElementAccessExpression(expression)) && ts.isIdentifier(expression.expression)) names.push(expression.expression.text);
      if (crossFile) safe = false;
    }
    for (const name of names) {
      const symbol = valueBinding(state, file, name, child);
      if (crossFile || !moduleBinding(symbol, file) || destination && symbol !== valueBinding(state, file, name, destination)) safe = false;
    }
    if (safe) ts.forEachChild(child, visit);
  }
  visit(node);
  return safe;
}
function structureSafe(state, file, node, duplicating) {
  let safe = true;
  function visit(child) {
    if (jsx(child) && protectedNode(child) || ts.isJsxSpreadAttribute(child)) safe = false;
    if (ts.isJsxAttribute(child) && (["key", "ref", "dangerouslySetInnerHTML", SOURCE_MARKER, INSTANCE_MARKER].includes(child.name.getText()) || /^on[A-Z]/.test(child.name.getText()) || duplicating && child.name.getText() === "id")) safe = false;
    if (ts.isJsxExpression(child) && literal(child.expression) === null) {
      const attr = child.parent;
      const staticStyle = ts.isJsxAttribute(attr) && attr.name.getText() === "style" && styleInfo(attr);
      const staticModule = ts.isJsxAttribute(attr) && attr.name.getText() === "className" && moduleInfo(state, file, attr);
      if (!staticStyle && !staticModule) safe = false;
    }
    ts.forEachChild(child, visit);
  }
  visit(node);
  return safe;
}
function analyze(files) {
  if (!files || typeof files !== "object" || Array.isArray(files)) fail("Expected a source file map");
  const state = { files, parsed: new Map(), definitions: new Map(), imports: new Map(), nodes: [], ids: new Map(), checkers: new Map() };
  for (const name of Object.keys(files).sort()) {
    if (typeof files[name] !== "string") fail("Expected source text");
    if (!/\.[jt]sx?$/.test(name)) continue;
    const file = parse(name, files[name]);
    if (file.parseDiagnostics.length) continue;
    state.parsed.set(name, file);
    state.definitions.set(name, getDefinitions(file));
    state.imports.set(name, importsOf(files, file));
  }
  for (const file of state.parsed.values()) {
    const stamp = hash(file.text).toString(36);
    let ordinal = 0;
    function visit(node, parent) {
      if (jsx(node)) {
        const opening = open(node), tag = opening.tagName.getText(file);
        const intrinsic = /^[a-z]/.test(tag) && !tag.includes(".");
        const definition = intrinsic ? null : instanceDefinition(state, file, tag, opening.tagName);
        let id = hash(file.fileName + ":" + ordinal++);
        while (!id || state.ids.has(id)) id = (id + 1) & 0x7fffffff;
        const attrs = new Map();
        let spread = false;
        for (const attr of opening.attributes.properties) {
          if (ts.isJsxSpreadAttribute(attr)) spread = true;
          else {
            const name = attr.name.getText(file);
            if (attrs.has(name)) spread = true;
            attrs.set(name, attr);
          }
        }
        const props = Object.create(null);
        const editableProps = [];
        for (const [name, attr] of attrs) {
          const value = attrValue(attr);
          if (value !== null && !["style", "className", "key", "ref", SOURCE_MARKER, INSTANCE_MARKER, "dangerouslySetInnerHTML"].includes(name) && !/^on[A-Z]/.test(name)) {
            props[name] = value;
            if (!spread) editableProps.push(name);
          }
        }
        const declared = declaredProps(definition);
        const propOptions = Object.fromEntries([...declared].filter(([, prop]) => prop.options).map(([name, prop]) => [name, prop.options]));
        if (!spread && definition) {
          for (const name of declared.keys()) if (["variant", "size"].includes(name) && !attrs.has(name)) editableProps.push(name);
        }
        const protectedSource = protectedNode(node) || attrs.has(SOURCE_MARKER) || attrs.has(INSTANCE_MARKER);
        const inDynamicContext = dynamicContext(node);
        const style = styleInfo(attrs.get("style"));
        const className = staticClass(attrs.get("className"));
        const module = moduleInfo(state, file, attrs.get("className"));
        const text = staticText(node);
        const sibling = !protectedSource && !inDynamicContext && !spread && directChild(node);
        const structure = sibling && structureSafe(state, file, node, false);
        const bridge = definition && rootBridge(definition);
        const slot = childrenSlot(definition);
        const canGroup = structure && stableReferences(state, file, node);
        const canUngroup = canGroup && CONTAINERS.has(tag) && (!attrs.size || attrs.size === 1 && attrs.has("style") && !!style) && ts.isJsxElement(node) && node.children.some(jsx);
        const canExtract = canGroup || !protectedSource && !inDynamicContext && !spread && intrinsic && returnsRoot(parentFunction(node) || {}) === node && structureSafe(state, file, node, false) && stableReferences(state, file, node);
        const canStyle = !protectedSource && !spread && style !== null && (intrinsic || !!bridge && forwardedStyle(definition));
        const wrapper = !protectedSource && !spread && !inDynamicContext && bridge && !canStyle ? layoutWrapper(node, definition, parent, attrs, style, className, module) : null;
        const canLayout = !inDynamicContext && (canStyle && (className !== null || !!module) || !!wrapper);
        const canText = !protectedSource && !spread && text !== null && !attrs.has("dangerouslySetInnerHTML") && !attrs.has("children") && (intrinsic || !!definition);
        const info = {
          id, stamp, tag: intrinsic ? tag : (definition && directRoot(definition) ? open(definition.root).tagName.getText() : tag), component: tag, source: file.fileName,
          line: file.getLineAndCharacterOfPosition(node.getStart(file)).line + 1, parent: parent?.id ?? null,
          text, props, editableProps: protectedSource ? [] : editableProps, propOptions, style: style?.values || {}, className: className || "",
          module: module ? { source: module.source, selector: module.selector, values: module.rule.values } : null,
          canStyle,
          canClass: !protectedSource && !spread && intrinsic && className !== null,
          canModule: !protectedSource && !spread && !!module,
          canMove: structure, canDuplicate: structure && structureSafe(state, file, node, true), canDelete: structure, canText,
          canLayout, canGroup, canUngroup, canExtract, canCopy: structure && structureSafe(state, file, node, true),
          canSwap: structure && !intrinsic && !!definition && !!bridge, slot,
          canPlaceSibling: sibling,
          canInsert: !protectedSource && !inDynamicContext && !spread && (intrinsic && CONTAINERS.has(tag) || slot && CONTAINERS.has(open(definition.root).tagName.getText())) && !attrs.has("dangerouslySetInnerHTML") && !attrs.has("children"),
          instance: !!bridge, componentSource: definition?.file.fileName ?? null,
          reason: protectedSource ? "Protected source element" : spread ? "Spread or duplicate props are protected" : inDynamicContext ? "Repeated or conditional source: structural edits are protected" : !intrinsic && !bridge ? "Component has no unambiguous rendered root" : null,
        };
        const record = { id, node, opening, file, attrs, info, definition, bridge, intrinsic, style, module, wrapper };
        state.ids.set(id, record);
        state.nodes.push(record);
        parent = record;
      }
      ts.forEachChild(node, child => visit(child, parent));
    }
    visit(file, null);
  }
  return state;
}
function attributePosition(record) { return record.opening.attributes.end; }
function instrument(state) {
  const changes = new Map();
  function add(file, change) {
    if (!changes.has(file)) changes.set(file, []);
    changes.get(file).push(change);
  }
  const bridged = new Set();
  const rootBindings = new Map();
  for (const record of state.nodes) {
    if (!record.bridge || record.attrs.has(INSTANCE_MARKER) || record.attrs.has(SOURCE_MARKER)) continue;
    add(record.file.fileName, insert(attributePosition(record), ` ${INSTANCE_MARKER}="${record.id}"`));
    if (bridged.has(record.definition)) continue;
    bridged.add(record.definition);
    if (record.bridge.change) add(record.definition.file.fileName, record.bridge.change);
    rootBindings.set(record.definition.root, record.bridge.expression);
  }
  for (const record of state.nodes) {
    if (!record.intrinsic || record.attrs.has(SOURCE_MARKER) || record.attrs.has(INSTANCE_MARKER)) continue;
    const instance = rootBindings.get(record.node);
    const instanceAttribute = instance ? ` ${INSTANCE_MARKER}={${instance}}` : "";
    add(record.file.fileName, insert(attributePosition(record), ` ${SOURCE_MARKER}="${record.id}"${instanceAttribute} data-fc-stamp="${record.info.stamp}"`));
  }
  return Object.fromEntries([...changes].map(([file, edits]) => [file, edit(state.files[file], edits)]));
}

function patchValues(values) {
  if (!values || typeof values !== "object" || Array.isArray(values)) fail("Expected CSS property values");
  for (const [name, value] of Object.entries(values)) {
    if (!/^(?:--[\w-]+|-?[a-z][a-z0-9-]*)$/.test(name)) fail("Invalid CSS property name");
    if (value === null) continue;
    if (typeof value !== "string" || !value.trim()) fail("Expected a literal CSS value");
    const pieces = cssPieces(value, ";{}");
    if (!pieces || pieces.length !== 1 || value.includes("/*")) fail("Invalid CSS property value");
  }
  return Object.entries(values);
}
function jsxString(value) { return `{${JSON.stringify(value)}}`; }
function jsxAttributeString(value) {
  return '"' + value.replace(/&/g, "&amp;").replace(/"/g, "&quot;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/\r/g, "&#13;").replace(/\n/g, "&#10;") + '"';
}
function jsxChildString(value) {
  if (/^[ \t]|[ \t]$|[\r\n]/.test(value)) return jsxString(value);
  return value.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/\{/g, "&#123;").replace(/\}/g, "&#125;");
}
function attributeEdit(record, name, value) {
  const attr = record.attrs.get(name);
  if (attr) return replace(attr, `${name}=${value}`);
  return insert(attributePosition(record), ` ${name}=${value}`);
}
function styleEdits(record, values) {
  if (!record.info.canStyle) fail("Inline style is dynamic or protected");
  const changes = [], additions = [];
  const { object, properties } = record.style;
  const patch = new Map(patchValues(values));
  for (const [name, value] of patch) {
    const property = properties.get(name);
    if (value === null) continue;
    if (property) changes.push(replace(property.initializer, JSON.stringify(value)));
    else {
      const key = camel(name);
      additions.push(`${/^[a-zA-Z_$][\w$]*$/.test(key) ? key : JSON.stringify(key)}: ${JSON.stringify(value)}`);
    }
  }
  // Multiple removals are applied through a single literal reconstruction. The
  // surviving property source is kept verbatim and comments require manual edit.
  if (object && [...patch].some(([name, value]) => value === null && properties.has(name))) {
    if (object.getText().includes("/*") || object.getText().includes("//")) fail("Cannot safely remove style properties carrying comments");
    const surviving = object.properties.filter(prop => patch.get(kebab(propertyName(prop.name))) !== null).map(prop => {
      const key = kebab(propertyName(prop.name));
      return patch.has(key) ? `${prop.name.getText()}: ${JSON.stringify(patch.get(key))}` : prop.getText();
    });
    return [replace(object, `{ ${[...surviving, ...additions].join(", ")} }`)];
  }
  if (additions.length) {
    if (!object) changes.push(attributeEdit(record, "style", `{{ ${additions.join(", ")} }}`));
    else {
      const prefix = object.properties.length && !object.properties.hasTrailingComma ? ", " : " ";
      changes.push(insert(object.properties.end, prefix + additions.join(", ")));
    }
  }
  return changes;
}
function layoutEdits(record, values) {
  if (record.info.canStyle) return styleEdits(record, values);
  if (!record.wrapper) fail("Component layout cannot be safely edited");
  const properties = Object.fromEntries(patchValues(values).filter(([, value]) => value !== null).map(([name, value]) => [camel(name), value]));
  if (!Object.keys(properties).length) fail("Choose a layout property for the wrapper");
  if (record.wrapper === "span" && !own(properties, "display")) properties.display = "inline-block";
  const value = `<${record.wrapper} style={${JSON.stringify(properties)}}>${record.node.getText()}</${record.wrapper}>`;
  return [replace(record.node, value)];
}
function moduleEdits(record, values, files) {
  if (!record.info.canModule || !record.module) fail("No editable CSS module rule is linked to this element");
  const { source, rule } = record.module;
  const changes = [], additions = [];
  for (const [name, value] of patchValues(values)) {
    const declaration = rule.declarations.get(name);
    if (declaration && value === null) changes.push({ start: declaration.start, end: declaration.end, value: "" });
    else if (declaration) changes.push({ start: declaration.valueStart, end: declaration.valueEnd, value: ` ${value}` });
    else if (value !== null) additions.push(`${name}: ${value};`);
  }
  if (additions.length) {
    const original = files[source].slice(rule.start, rule.end);
    const trailing = original.match(/\s*$/)[0];
    const at = rule.end - trailing.length;
    const prefix = original.trimEnd() && !original.trimEnd().endsWith(";") ? ";" : "";
    const multiLine = original.includes("\n");
    const indent = original.match(/\n([ \t]+)\S/)?.[1] || "  ";
    changes.push(insert(at, prefix + (multiLine ? "\n" + indent : " ") + additions.join(multiLine ? "\n" + indent : " ")));
  }
  return { file: source, text: edit(files[source], changes), selected: record.id };
}
function parentFunction(node) {
  for (let parent = node.parent; parent; parent = parent.parent) if (ts.isFunctionLike(parent)) return parent;
  return null;
}
function indentAt(file, offset) {
  const start = file.text.lastIndexOf("\n", offset - 1) + 1;
  const leading = file.text.slice(start, offset);
  return /^[ \t]*$/.test(leading) && start > 0 ? leading : null;
}
function placement(record, position) {
  if (position === "inside") {
    if (!record.info.canInsert) fail("Target cannot contain a new child");
    if (ts.isJsxSelfClosingElement(record.node)) return { at: record.node.end - 2, replaceEnd: record.node.end, prefix: ">", suffix: `</${record.opening.tagName.getText()}>` };
    const at = record.node.closingElement.getStart();
    const indent = indentAt(record.file, at);
    if (indent !== null) {
      const child = record.node.children.find(jsx);
      const childIndent = child ? indentAt(record.file, child.getStart()) : null;
      const extra = childIndent?.startsWith(indent) ? childIndent.slice(indent.length) : "  ";
      return { at, prefix: extra, suffix: "\n" + indent };
    }
    return { at, prefix: "", suffix: "" };
  }
  if (!["before", "after"].includes(position) || !record.info.canPlaceSibling) fail("Target is not an editable JSX child");
  const indent = indentAt(record.file, record.node.getStart());
  const newline = indent === null ? "" : "\n" + indent;
  return position === "before" ? { at: record.node.getStart(), prefix: "", suffix: newline } : { at: record.node.end, prefix: newline, suffix: "" };
}
function placeChange(place, content) { return { start: place.at, end: place.replaceEnd ?? place.at, value: place.prefix + content + place.suffix }; }
function relativeImport(from, to) {
  let specifier = path.relative(path.dirname(from), to).replace(/\.[jt]sx?$/, "");
  if (!specifier.startsWith(".")) specifier = "./" + specifier;
  return specifier;
}
function insertionReason(definition, swapping = false) {
  for (const [prop, specification] of declaredProps(definition)) {
    if (!swapping && specification.required) return `Component requires the ${prop} prop. Configure the component in code before inserting it.`;
  }
  const first = definition.fn.parameters[0];
  if (first && ts.isIdentifier(first.name) && !first.questionToken && !first.initializer && !declaredProps(definition).size) return "Component props cannot be determined from its source";
  if (hasModifier(definition.fn, ts.SyntaxKind.AsyncKeyword)) return "Async components must be placed in a compatible server rendering context from code";
  const firstStatement = definition.file.statements[0];
  if (firstStatement && ts.isExpressionStatement(firstStatement) && ts.isStringLiteral(firstStatement.expression) && firstStatement.expression.text === "use server") return "Server-only modules must be placed in code";
  return null;
}
function importsSource(state, from, source, visited = new Set()) {
  if (from === source) return true;
  if (visited.has(from)) return false;
  visited.add(from);
  const imports = state.imports.get(from);
  return imports && [...imports.values()].some(entry => importsSource(state, entry.source, source, visited));
}
function validateParent(state, record, position, originalParent) {
  let parent = position === "inside" ? record.node : record.node.parent;
  if (parent === originalParent) return;
  while (ts.isJsxFragment(parent)) parent = parent.parent;
  if (jsx(parent) && !CONTAINERS.has(open(parent).tagName.getText()) && !state.nodes.find(r => r.node === parent)?.info.canInsert) fail("Target parent cannot be safely assumed to accept this element");
}
function rendersComponent(state, definition, fn, visited = new Set()) {
  if (definition.fn === fn) return true;
  if (visited.has(definition)) return false;
  visited.add(definition);
  return state.nodes.some(record => record.definition && parentFunction(record.node) === definition.fn && rendersComponent(state, record.definition, fn, visited));
}
function insertionComponent(state, record, action, swapping = false) {
  const { source, name } = action;
  const definition = state.definitions.get(source)?.get(name);
  if (!definition?.exported && !(localOnlyComponent(definition) && source === record.file.fileName)) fail("Component is not exported or is private to another route file");
  const reason = insertionReason(definition, swapping);
  if (reason) fail(reason);
  if (rendersComponent(state, definition, parentFunction(record.node))) fail("Cannot insert a component into its own rendering");
  if (source === record.file.fileName) {
    if (!definitionBinding(state, definition, record.node)) fail("Component binding is shadowed or unavailable at the target");
    return { tag: name, changes: [] };
  }
  if (importsSource(state, source, record.file.fileName)) fail("Insertion would create a circular component import");
  for (const [tag] of state.imports.get(record.file.fileName)) if (instanceDefinition(state, record.file, tag, record.node) === definition) return { tag, changes: [] };
  // Import aliases avoid shadowing existing identifiers, including locals.
  let tag = name;
  const identifiers = identifiersIn(record.file);
  while (identifiers.has(tag)) tag += "Preview";
  const clause = definition.defaultExport ? tag : `{ ${name}${tag === name ? "" : ` as ${tag}`} }`;
  const statement = `import ${clause} from ${JSON.stringify(relativeImport(record.file.fileName, source))};`;
  const lastImport = record.file.statements.filter(ts.isImportDeclaration).at(-1);
  const directives = [];
  for (const stmt of record.file.statements) {
    if (!ts.isExpressionStatement(stmt) || !ts.isStringLiteral(stmt.expression)) break;
    directives.push(stmt);
  }
  const anchor = lastImport || directives.at(-1);
  const change = anchor ? insert(anchor.end, `\n${statement}`) : insert(record.file.statements[0]?.getStart() ?? 0, `${statement}\n`);
  return { tag, changes: [change] };
}
function mappedOffset(offset, changes) {
  let result = offset;
  for (const change of changes) if (change.start < offset) result += change.value.length - (change.end - change.start);
  return result;
}
function selectedRecords(state, action, record) {
  const ids = action.ids === undefined ? [record.id] : action.ids;
  if (!Array.isArray(ids) || !ids.length || ids.length > 256 || new Set(ids).size !== ids.length || !ids.includes(record.id)) fail("Invalid source selection");
  const records = ids.map(id => state.ids.get(id));
  if (records.some(r => !r || r.file !== record.file)) fail("Selection must belong to one source file");
  const sorted = records.sort((a, b) => a.node.getStart() - b.node.getStart());
  if (sorted.some((r, i) => i && sorted[i - 1].node.end > r.node.getStart())) fail("Selection cannot contain an element and its descendant");
  return sorted;
}
function requireSiblings(records) {
  const parent = records[0].node.parent;
  if (!records.every(r => directChild(r.node) && r.node.parent === parent)) fail("Select siblings in the same JSX parent");
  return parent;
}
function contiguousSelection(records) {
  const parent = requireSiblings(records);
  const first = parent.children.indexOf(records[0].node), last = parent.children.indexOf(records.at(-1).node);
  const selected = new Set(records.map(r => r.node));
  if (parent.children.slice(first, last + 1).some(child => !selected.has(child) && !(ts.isJsxText(child) && !child.text.trim()))) fail("Select contiguous siblings without intervening content");
  return { start: records[0].node.getStart(), end: records.at(-1).node.end };
}
function joinedContent(records, place) {
  const indent = place.prefix.match(/\n([ \t]*)$/)?.[1] ?? place.suffix.match(/\n([ \t]*)$/)?.[1] ?? "";
  const delimiter = indent ? "\n" + indent : "";
  let content = "";
  const offsets = [];
  for (const [index, record] of records.entries()) {
    const previous = records[index - 1];
    if (previous) {
      const between = previous.node.parent === record.node.parent ? record.file.text.slice(previous.node.end, record.node.getStart()) : null;
      content += between !== null && !between.trim() ? between : delimiter;
    }
    offsets.push(content.length);
    content += record.node.getText();
  }
  return { content, offsets };
}
function structuralTransfer(state, records, target, position, moving) {
  const file = records[0].file;
  if (!target) fail("Unknown target element");
  const crossFile = target.file !== file;
  if (moving && (crossFile || records.some(r => treeRoot(target.node) !== treeRoot(r.node)))) fail("Move must stay within one JSX tree");
  const place = placement(target, position);
  for (const record of records) {
    if (!record.info[moving ? "canMove" : "canCopy"]) fail("Element contains dynamic or unique bindings");
    if (!crossFile && containsNode(record.node, target.node) && moving) fail("Move must stay outside its own subtree");
    if (!crossFile && place.at > record.node.getStart() && place.at < record.node.end && moving) fail("Move would overlap its own source");
    validateParent(state, target, position, crossFile ? null : record.node.parent);
    if (!crossFile && treeRoot(record.node) === treeRoot(target.node)) continue;
    if (!stableReferences(state, file, record.node, target.node, crossFile)) fail("Source contains bindings or classes unavailable at the paste target");
    if (state.nodes.some(child => child.file === file && child.definition && containsNode(record.node, child.node) && rendersComponent(state, child.definition, parentFunction(target.node)))) fail("Paste would introduce recursive component rendering");
  }
  const removals = moving ? records.map(r => replace(r.node, "")) : [];
  const { content, offsets } = joinedContent(records, place);
  const addition = placeChange(place, content);
  const anchor = mappedOffset(place.at, removals) + place.prefix.length;
  return { file: target.file, changes: [...removals, addition], offsets: offsets.map(offset => anchor + offset) };
}
function wrapSelection(state, records, action) {
  if (records.some(r => !r.info.canGroup)) fail("Selection contains dynamic or protected JSX");
  const tag = action.tag ?? "div";
  if (!CONTAINERS.has(tag)) fail("Wrapper must be a supported intrinsic container");
  const range = contiguousSelection(records);
  validateParent(state, records[0], "before", null);
  const content = records[0].file.text.slice(range.start, range.end);
  return { changes: [{ ...range, value: `<${tag}>${content}</${tag}>` }], offsets: [range.start] };
}
function unwrapSelection(state, records) {
  const changes = [], children = [];
  for (const record of records) {
    if (!record.info.canUngroup) fail("Only a container without protected attributes can be safely ungrouped");
    validateParent(state, record, "before", null);
    const { node } = record;
    changes.push(replace(node, record.file.text.slice(record.opening.end, node.closingElement.getStart())));
    for (const child of node.children.filter(jsx)) children.push({ record, child });
  }
  // Opening and closing tags vanish, while children preserve their source.
  const offsets = children.map(({ record, child }) => mappedOffset(record.node.getStart(), changes) + child.getStart() - record.opening.end);
  return { changes, offsets };
}
function identifiersIn(file) {
  const identifiers = new Set();
  function visit(node) {
    if (ts.isIdentifier(node)) identifiers.add(node.text);
    ts.forEachChild(node, visit);
  }
  visit(file);
  return identifiers;
}
function uniqueName(identifiers, base) {
  let name = base;
  while (identifiers.has(name)) name += "_";
  return name;
}
function extractSelection(state, records, action) {
  if (records.some(r => !r.info.canExtract)) fail("Selection contains dynamic or protected bindings");
  const file = records[0].file;
  const name = action.name;
  const identifiers = identifiersIn(file);
  if (typeof name !== "string" || !componentName(name) || identifiers.has(name)) fail("Choose an unused PascalCase component name");
  if (action.slot !== undefined && typeof action.slot !== "boolean") fail("Expected a children slot option");
  const range = records.length === 1 ? { start: records[0].node.getStart(), end: records[0].node.end } : contiguousSelection(records);
  let root = file.text.slice(range.start, range.end), caller = `<${name} />`, parameter = "";
  if (records.length > 1 || !records[0].intrinsic) {
    validateParent(state, records[0], "before", null);
    root = `<div>${root}</div>`;
  }
  if (action.slot) {
    let children, opening, closing;
    if (records.length > 1 || !records[0].intrinsic) {
      children = file.text.slice(range.start, range.end);
      opening = "<div>";
      closing = "</div>";
    } else {
      const record = records[0];
      if (!CONTAINERS.has(record.info.tag) || !record.info.canInsert) fail("Select a container that supports a children slot");
      const { node } = record;
      if (ts.isJsxSelfClosingElement(node)) {
        children = "";
        opening = node.getText().slice(0, -2).trimEnd() + ">";
        closing = `</${record.info.tag}>`;
      } else {
        children = file.text.slice(record.opening.end, node.closingElement.getStart());
        opening = record.opening.getText();
        closing = node.closingElement.getText();
      }
    }
    const slot = uniqueName(identifiers, "__fcSlotChildren");
    root = `${opening}{${slot}}${closing}`;
    caller = `<${name}>${children}</${name}>`;
    parameter = `{ children: ${slot} = null }`;
    if (/\.tsx?$/.test(file.fileName)) parameter += ": { children?: import(\"react\").ReactNode }";
  }
  const declaration = `\n\n${routeEntryFile(file) ? "" : "export "}function ${name}(${parameter}) {\n  return (${root});\n}\n`;
  return { changes: [{ ...range, value: caller }, insert(file.text.length, declaration)], offsets: [range.start] };
}
function propsCompatible(record, definition) {
  const props = declaredProps(definition);
  const supplied = new Set();
  for (const [name, attr] of record.attrs) {
    if (name === "children") fail("Explicit children attributes are protected");
    if (!props.has(name) || attrValue(attr) === null) fail(`Target component cannot accept the ${name} prop`);
    const { options, types } = props.get(name);
    const value = attrValue(attr);
    if (options && !options.includes(value)) fail(`Target component does not accept the ${name} value`);
    if (types?.length) {
      const expression = attr.initializer && ts.isJsxExpression(attr.initializer) && peel(attr.initializer.expression);
      const matches = types.some(type => type.kind === ts.SyntaxKind.StringKeyword && (!expression || stringLiteral(expression) !== null) && !!attr.initializer ||
        type.kind === ts.SyntaxKind.NumberKeyword && expression && (ts.isNumericLiteral(expression) || ts.isPrefixUnaryExpression(expression)) ||
        type.kind === ts.SyntaxKind.BooleanKeyword && (!attr.initializer || expression && [ts.SyntaxKind.TrueKeyword, ts.SyntaxKind.FalseKeyword].includes(expression.kind)) ||
        ts.isLiteralTypeNode(type) && literal(type.literal) === value && (ts.isStringLiteral(type.literal) ? !!attr.initializer && (!expression || stringLiteral(expression) !== null) : expression?.kind === type.literal.kind));
      if (!matches) fail(`Target component has an incompatible ${name} prop type`);
    }
    supplied.add(name);
  }
  if (ts.isJsxElement(record.node) && record.node.children.some(child => !ts.isJsxText(child) || child.text.trim())) {
    if (!childrenSlot(definition)) fail("Target component has no direct children slot");
    supplied.add("children");
  }
  for (const [name, specification] of props) if (specification.required && !supplied.has(name)) fail(`Target component requires the ${name} prop`);
}
function swapSelection(state, record, action) {
  if (!record.info.canSwap) fail("Select an editable component instance");
  const definition = state.definitions.get(action.source)?.get(action.name);
  if ((!definition?.exported && !(localOnlyComponent(definition) && action.source === record.file.fileName)) || !directRoot(definition)) fail("Target component has no supported rendered root or is private to another route file");
  propsCompatible(record, definition);
  const component = insertionComponent(state, record, action, true);
  const changes = [...component.changes, replace(record.opening.tagName, component.tag)];
  if (ts.isJsxElement(record.node)) changes.push(replace(record.node.closingElement.tagName, component.tag));
  return { changes, offsets: [mappedOffset(record.node.getStart(), component.changes)] };
}

function applyAction(state, action) {
  const record = state.ids.get(action.id);
  if (!record) fail("Unknown source element");
  let { file } = record;
  const { node, info } = record;
  let changes = [], selectionOffsets = [node.getStart()], primary = 0, fallback = null;
  const name = action.name, value = action.value;
  switch (action.kind) {
    case "text":
      if (!info.canText || typeof value !== "string") fail("Text contains dynamic or protected children");
      changes.push({ start: record.opening.end, end: node.closingElement.getStart(), value: jsxChildString(value) });
      break;
    case "prop": {
      if (!info.editableProps.includes(name) || typeof value !== "string") fail("Prop is dynamic, undeclared or protected");
      if (info.propOptions[name] && !info.propOptions[name].includes(value)) fail("Value is outside the component's declared options");
      const attr = record.attrs.get(name);
      const expr = attr?.initializer && ts.isJsxExpression(attr.initializer) && peel(attr.initializer.expression);
      let representation = jsxAttributeString(value);
      if (attr && (!attr.initializer || expr?.kind === ts.SyntaxKind.TrueKeyword || expr?.kind === ts.SyntaxKind.FalseKeyword)) {
        if (!["true", "false"].includes(value)) fail("Expected a boolean prop value");
        representation = `{${value}}`;
      } else if (expr && (ts.isNumericLiteral(expr) || ts.isPrefixUnaryExpression(expr))) {
        if (!/^-?(?:\d+\.?\d*|\.\d+)(?:[eE][+-]?\d+)?$/.test(value) || !Number.isFinite(Number(value))) fail("Expected a numeric prop value");
        representation = `{${value}}`;
      }
      changes.push(attributeEdit(record, name, representation));
      break;
    }
    case "class":
      if (!info.canClass || typeof value !== "string") fail("Class name is dynamic or protected");
      // A quoted JSX class is visible to Tailwind scanners as a static literal.
      changes.push(attributeEdit(record, "className", jsxAttributeString(value)));
      break;
    case "style": changes = styleEdits(record, action.values); break;
    case "styles": {
      const edits = action.edits;
      if (!Array.isArray(edits) || !edits.length || edits.length > 256 || new Set(edits.map(e => e.id)).size !== edits.length || !edits.some(e => e.id === record.id)) fail("Invalid batch style edits");
      for (const { id, values } of edits) {
        const target = state.ids.get(id);
        if (!target || target.file !== file || !target.info.canLayout) fail("Layout style is dynamic, protected or belongs to another file");
        changes.push(...layoutEdits(target, values));
      }
      const selection = selectedRecords(state, action, record);
      selectionOffsets = selection.map(r => mappedOffset(r.node.getStart(), changes));
      primary = selection.indexOf(record);
      break;
    }
    case "module": return { ok: true, ...moduleEdits(record, action.values, state.files), selection: [record.id] };
    case "delete": {
      const records = selectedRecords(state, action, record);
      if (records.some(r => !r.info.canDelete)) fail("Element cannot be safely deleted");
      changes = records.map(r => replace(r.node, ""));
      fallback = info.parent;
      selectionOffsets = [];
      const parent = state.ids.get(fallback);
      if (parent && !records.some(r => containsNode(r.node, parent.node))) selectionOffsets = [mappedOffset(parent.node.getStart(), changes)];
      break;
    }
    case "duplicate": {
      const records = selectedRecords(state, action, record);
      if (records.some(r => !r.info.canDuplicate)) fail("Element contains dynamic or unique bindings");
      requireSiblings(records);
      const transfer = structuralTransfer(state, records, records.at(-1), "after", false);
      changes = transfer.changes;
      selectionOffsets = transfer.offsets;
      primary = records.indexOf(record);
      break;
    }
    case "move":
    case "paste": {
      const records = selectedRecords(state, action, record);
      const target = state.ids.get(action.target);
      const transfer = structuralTransfer(state, records, target, action.position || "inside", action.kind === "move");
      file = transfer.file;
      changes = transfer.changes;
      selectionOffsets = transfer.offsets;
      primary = records.indexOf(record);
      break;
    }
    case "group":
    case "wrap": {
      const wrapped = wrapSelection(state, selectedRecords(state, action, record), action);
      changes = wrapped.changes;
      selectionOffsets = wrapped.offsets;
      break;
    }
    case "ungroup": {
      const unwrapped = unwrapSelection(state, selectedRecords(state, action, record));
      changes = unwrapped.changes;
      selectionOffsets = unwrapped.offsets;
      break;
    }
    case "extract": {
      const extracted = extractSelection(state, selectedRecords(state, action, record), action);
      changes = extracted.changes;
      selectionOffsets = extracted.offsets;
      break;
    }
    case "swap": {
      const swapped = swapSelection(state, record, action);
      changes = swapped.changes;
      selectionOffsets = swapped.offsets;
      break;
    }
    case "insert": {
      const place = placement(record, action.position || "inside");
      validateParent(state, record, action.position || "inside", null);
      const component = insertionComponent(state, record, action);
      changes = [...component.changes, placeChange(place, `<${component.tag} />`)];
      selectionOffsets = [mappedOffset(place.at, component.changes) + place.prefix.length];
      break;
    }
    default: fail("Unsupported source edit action");
  }
  const updated = edit(file.text, changes);
  if (parse(file.fileName, updated).parseDiagnostics.length) fail("The edit would create invalid JSX");
  const revised = analyze({ ...state.files, [file.fileName]: updated });
  const atOffset = offset => revised.nodes.find(r => r.file.fileName === file.fileName && r.node.getStart() === offset)?.id ?? null;
  const selection = selectionOffsets.map(atOffset).filter(id => id !== null);
  const selected = selection[primary] ?? selection[0] ?? fallback;
  return { ok: true, file: file.fileName, text: updated, selected, selection, index: describe(revised) };
}
function hotSignature(file) {
  const changes = [];
  function visit(node) {
    if (ts.isJsxText(node)) changes.push({ start: node.pos, end: node.end, value: "" });
    else if (ts.isJsxExpression(node) && (ts.isJsxElement(node.parent) || ts.isJsxFragment(node.parent)) && stringLiteral(node.expression) !== null) changes.push(replace(node, ""));
    else if (ts.isJsxAttribute(node) && node.name.getText() === "style" && styleInfo(node)) changes.push({ start: node.pos, end: node.end, value: "" });
    else ts.forEachChild(node, visit);
  }
  visit(file);
  return createHash("sha256").update(edit(file.text, changes)).digest("hex");
}
function describe(state) {
  const library = [...state.definitions.values()].flatMap(components => [...components.values()].filter(def => def.exported || localOnlyComponent(def)).map(def => {
    const reason = insertionReason(def);
    return { name: def.name, source: def.file.fileName, defaultExport: def.defaultExport, localOnly: localOnlyComponent(def), canInsert: !reason, canSwap: !!directRoot(def) && !insertionReason(def, true), slot: childrenSlot(def), reason };
  }));
  return { ok: true, instrumented: instrument(state), nodes: state.nodes.map(record => record.info), library, hotSignatures: Object.fromEntries([...state.parsed].map(([name, file]) => [name, hotSignature(file)])) };
}
function run(request) {
  const state = analyze(request.files);
  return request.action ? applyAction(state, request.action) : describe(state);
}
if (require.main === module) {
  const lines = readline.createInterface({ input: process.stdin, crlfDelay: Infinity, terminal: false });
  lines.on("line", line => {
    try { process.stdout.write(JSON.stringify(run(JSON.parse(line))) + "\n"); }
    catch (error) { process.stdout.write(JSON.stringify({ ok: false, error: error.message }) + "\n"); }
  });
}
module.exports = { run };
