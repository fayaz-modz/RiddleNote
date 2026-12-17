import { HighlightStyle, syntaxHighlighting } from "@codemirror/language";
import type { Extension } from "@codemirror/state";
import { tags } from "@lezer/highlight";

export const riddlenoteHighlightStyle = HighlightStyle.define([
  {
    tag: [
      tags.keyword,
      tags.controlKeyword,
      tags.operatorKeyword,
      tags.definitionKeyword,
      tags.moduleKeyword,
    ],
    color: "var(--rn-hl-keyword)",
    fontWeight: "500",
  },
  {
    tag: [tags.string, tags.special(tags.string), tags.attributeValue],
    color: "var(--rn-hl-string)",
  },
  {
    tag: [tags.number, tags.integer, tags.float, tags.bool, tags.null, tags.atom],
    color: "var(--rn-hl-number)",
  },
  {
    tag: [tags.comment, tags.lineComment, tags.blockComment, tags.docComment],
    color: "var(--rn-hl-comment)",
    fontStyle: "italic",
  },
  {
    tag: [tags.function(tags.variableName), tags.function(tags.propertyName)],
    color: "var(--rn-hl-function)",
  },
  {
    tag: [tags.typeName, tags.className, tags.tagName, tags.namespace],
    color: "var(--rn-hl-type)",
  },
  {
    tag: [tags.propertyName, tags.attributeName, tags.variableName],
    color: "var(--rn-hl-property)",
  },
  {
    tag: [tags.operator, tags.punctuation, tags.bracket],
    color: "var(--rn-hl-operator)",
  },
  {
    tag: [tags.regexp, tags.escape],
    color: "var(--rn-hl-regexp)",
  },
  {
    tag: [tags.meta, tags.processingInstruction, tags.labelName],
    color: "var(--rn-hl-meta)",
  },
  {
    tag: [tags.link, tags.url],
    color: "var(--rn-hl-meta)",
  },
  {
    tag: tags.heading,
    color: "var(--rn-hl-type)",
    fontWeight: "700",
  },
  {
    tag: tags.strong,
    fontWeight: "700",
  },
  {
    tag: tags.emphasis,
    fontStyle: "italic",
  },
  {
    tag: tags.monospace,
    color: "var(--rn-hl-string)",
  },
]);

export function createSyntaxHighlightExtension(): Extension {
  return syntaxHighlighting(riddlenoteHighlightStyle);
}
