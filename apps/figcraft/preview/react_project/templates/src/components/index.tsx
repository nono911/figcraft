import { createElement, Fragment, type ReactElement, type ReactNode } from "react";

/**
 * The page components describe the original export's template vocabulary.
 * Style and event-binding expressions are strings for the existing runtime.
 * The serializer consumes these React elements before any document logic runs.
 */
export interface TemplateProps {
  children?: ReactNode;
  style?: string;
  [attribute: string]: ReactNode;
}

export type ButtonVariant = "original" | "primary" | "secondary" | "danger";
export type ButtonSize = "original" | "small" | "medium" | "large";

export interface ButtonProps extends TemplateProps {
  variant?: ButtonVariant;
  size?: ButtonSize;
}

export function Page({ children }: { children?: ReactNode }): ReactElement {
  return createElement(Fragment, null, children);
}

function template(tag: string, component?: string) {
  return ({ children, ...attributes }: TemplateProps): ReactElement => {
    const props = component ? { ...attributes, "data-fc-component": component } : attributes;
    return createElement(tag, props, children);
  };
}

export const buttonDefaults: Pick<ButtonProps, "variant" | "size"> = /* @defaults */ {} /* @enddefaults */;

export function Button({
  variant = buttonDefaults.variant,
  size = buttonDefaults.size,
  ...attributes
}: ButtonProps): ReactElement {
  return createElement(buttonTemplate, {
    ...attributes,
    "data-fc-variant": variant,
    "data-fc-size": size,
  });
}

const buttonTemplate = template("button", "Button");
export const TextInput = template("input", "TextInput");
export const ScIf = template("sc-if");
export const ScFor = template("sc-for");
export const Style = template("style");

export const A = template("a", "A");
export const Article = template("article", "Article");
export const Aside = template("aside", "Aside");
export const B = template("b", "B");
export const Br = template("br", "Br");
export const Caption = template("caption", "Caption");
export const Circle = template("circle", "Circle");
export const Code = template("code", "Code");
export const Col = template("col", "Col");
export const Colgroup = template("colgroup", "Colgroup");
export const Dd = template("dd", "Dd");
export const Defs = template("defs", "Defs");
export const Details = template("details", "Details");
export const Div = template("div", "Div");
export const Dl = template("dl", "Dl");
export const Dt = template("dt", "Dt");
export const Ellipse = template("ellipse", "Ellipse");
export const Em = template("em", "Em");
export const Fieldset = template("fieldset", "Fieldset");
export const Footer = template("footer", "Footer");
export const Form = template("form", "Form");
export const G = template("g", "G");
export const H1 = template("h1", "H1");
export const H2 = template("h2", "H2");
export const H3 = template("h3", "H3");
export const H4 = template("h4", "H4");
export const Header = template("header", "Header");
export const Hr = template("hr", "Hr");
export const I = template("i", "I");
export const Img = template("img", "Img");
export const Label = template("label", "Label");
export const Legend = template("legend", "Legend");
export const Li = template("li", "Li");
export const Line = template("line", "Line");
export const LinearGradient = template("linearGradient", "LinearGradient");
export const Link = template("link", "Link");
export const Main = template("main", "Main");
export const Mark = template("mark", "Mark");
export const Mask = template("mask", "Mask");
export const Nav = template("nav", "Nav");
export const Ol = template("ol", "Ol");
export const Option = template("option", "Option");
export const Output = template("output", "Output");
export const P = template("p", "P");
export const Path = template("path", "Path");
export const Pattern = template("pattern", "Pattern");
export const Polygon = template("polygon", "Polygon");
export const Polyline = template("polyline", "Polyline");
export const Rect = template("rect", "Rect");
export const Section = template("section", "Section");
export const Select = template("select", "Select");
export const Small = template("small", "Small");
export const Span = template("span", "Span");
export const Stop = template("stop", "Stop");
export const Strong = template("strong", "Strong");
export const Summary = template("summary", "Summary");
export const Svg = template("svg", "Svg");
export const Table = template("table", "Table");
export const Tbody = template("tbody", "Tbody");
export const Td = template("td", "Td");
export const Text = template("text", "Text");
export const Textarea = template("textarea", "Textarea");
export const Tfoot = template("tfoot", "Tfoot");
export const Th = template("th", "Th");
export const Thead = template("thead", "Thead");
export const Time = template("time", "Time");
export const Tr = template("tr", "Tr");
export const U = template("u", "U");
export const Ul = template("ul", "Ul");
