#!/usr/bin/env bun
// Writes tests/golden/examples.json: made-up JSON values for every component schema.
//
// Each component gets four kinds of example: "full" (every property), "nulls" (nullable
// properties set to null), "required" (only the required properties) and one "variant-N"
// per member of a top-level union. Every example is checked against its schema with a small
// validator before it is written. Patterns are not checked.
//
// Usage: bun crates/api/tests/golden/make.ts          writes examples.json
//        bun crates/api/tests/golden/make.ts --check  exits 1 when the file is stale

import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import {
  Model,
  type Schema,
  isAnything,
  isForbidden,
  loadComponents,
} from "../../generate.ts";

const OUT_PATH = join(import.meta.dir, "examples.json");
const MAX_DEPTH = 24;

export interface Example {
  schema: string;
  rust: string;
  kind: string;
  value: unknown;
}

type Mode = "full" | "nulls" | "required";

function isNullOnlySchema(s: Schema): boolean {
  return s.type === "null" && Object.keys(s).every((k) => k === "type" || k === "description");
}

/** A made-up value that follows the schema. Numbers stay fractional so they round-trip as f64. */
function sample(model: Model, s: Schema, mode: Mode, depth: number): unknown {
  if (depth > MAX_DEPTH) throw new Error("example is nested too deeply");
  if (Array.isArray(s.anyOf)) {
    const split = model.splitNull(s);
    if (split.core === undefined) return null;
    if (split.nullable && mode === "nulls") return null;
    const core = split.core;
    if (Array.isArray(core.anyOf)) return sample(model, core.anyOf[0], mode, depth + 1);
    return sample(model, core, mode, depth + 1);
  }
  if (isAnything(s)) return "example";
  if (s.$ref !== undefined) return sample(model, model.resolve(s.$ref), mode, depth + 1);
  if (Array.isArray(s.allOf) && Object.keys(s).every((k) => k === "allOf" || k === "description")) {
    const members = s.allOf.filter((m: Schema) => Object.keys(m).some((k) => k !== "description"));
    if (members.length === 1) return sample(model, members[0], mode, depth + 1);
  }
  if (Array.isArray(s.enum)) return s.enum[0];
  if (isNullOnlySchema(s)) return null;
  switch (s.type) {
    case "string":
      return stringExample(s);
    case "integer":
      return numberExample(s, true);
    case "number":
      return numberExample(s, false);
    case "boolean":
      return true;
    case "array":
      return arrayExample(model, s, mode, depth);
    default:
      break;
  }
  if (s.type === "object" || s.properties !== undefined || s.additionalProperties !== undefined || s.patternProperties !== undefined || s.allOf !== undefined) {
    return objectExample(model, s, mode, depth);
  }
  throw new Error(`no example for ${JSON.stringify(s).slice(0, 160)}`);
}

function stringExample(s: Schema): string {
  const base = "example";
  const min: number = s.minLength ?? 0;
  return base.padEnd(min, "x");
}

function numberExample(s: Schema, integer: boolean): number {
  let v = integer ? 1 : 0.5;
  if (typeof s.minimum === "number") v = Math.max(v, s.minimum);
  if (typeof s.exclusiveMinimum === "number") v = Math.max(v, s.exclusiveMinimum + (integer ? 1 : 0.5));
  if (typeof s.maximum === "number" && v > s.maximum) v = s.maximum;
  return v;
}

function arrayExample(model: Model, s: Schema, mode: Mode, depth: number): unknown[] {
  if (Array.isArray(s.prefixItems)) {
    const prefix: Schema[] = s.prefixItems;
    const items = prefix.map((p) => sample(model, p, mode, depth + 1));
    if (s.items !== undefined && s.items !== false && JSON.stringify(s.items) !== JSON.stringify(prefix[0])) {
      throw new Error("prefixItems with extra items");
    }
    return items;
  }
  const minItems: number = s.minItems ?? 0;
  if (s.items === undefined) return ["example"];
  if (mode === "required" && minItems === 0) return [];
  return [sample(model, s.items, mode, depth + 1)];
}

function objectExample(model: Model, s: Schema, mode: Mode, depth: number): Record<string, unknown> {
  if (s.patternProperties !== undefined) {
    const value = Object.values<Schema>(s.patternProperties)[0]!;
    return { "example/key": sample(model, value, mode, depth + 1) };
  }
  const parts = model.objectPartsOf(s);
  if (parts === null) throw new Error(`object without parts: ${JSON.stringify(s).slice(0, 160)}`);
  const out: Record<string, unknown> = {};
  if (parts.props.size === 0 && parts.ap !== false) {
    out["example-key"] = parts.ap === undefined ? "example" : sample(model, parts.ap, mode, depth + 1);
    return out;
  }
  for (const [prop, schema] of parts.props) {
    if (isForbidden(schema)) continue;
    if (mode === "required" && !parts.required.has(prop)) continue;
    out[prop] = sample(model, schema, mode, depth + 1);
  }
  if (parts.ap !== undefined && parts.ap !== false && mode !== "required") {
    out["extra-key"] = sample(model, parts.ap, mode, depth + 1);
  }
  return out;
}

/** True when value is valid for the schema. Patterns are not checked. */
export function valid(model: Model, s: Schema | undefined, v: unknown, depth = 0): boolean {
  if (depth > MAX_DEPTH) throw new Error("validation is nested too deeply");
  if (s === undefined || s === true) return true;
  if (s.not !== undefined && Object.keys(s.not).length === 0) return false;
  if (s.$ref !== undefined) return valid(model, model.resolve(s.$ref), v, depth + 1);
  if (s.not !== undefined && valid(model, s.not, v, depth + 1)) return false;
  if (Array.isArray(s.anyOf) && !s.anyOf.some((m: Schema) => valid(model, m, v, depth + 1))) return false;
  if (Array.isArray(s.allOf) && !s.allOf.every((m: Schema) => valid(model, m, v, depth + 1))) return false;
  if (Array.isArray(s.enum) && !s.enum.some((e: unknown) => JSON.stringify(e) === JSON.stringify(v))) return false;
  if (s.type !== undefined) return validType(model, s, v, depth);
  if (s.properties !== undefined || s.additionalProperties !== undefined) return validType(model, { ...s, type: "object" }, v, depth);
  return true;
}

function validType(model: Model, s: Schema, v: unknown, depth: number): boolean {
  switch (s.type) {
    case "null":
      return v === null;
    case "string":
      return typeof v === "string" && v.length >= (s.minLength ?? 0);
    case "boolean":
      return typeof v === "boolean";
    case "integer":
      return Number.isInteger(v) && numberInBounds(s, v as number);
    case "number":
      return typeof v === "number" && numberInBounds(s, v);
    case "array":
      return validArray(model, s, v, depth);
    case "object":
      return validObject(model, s, v, depth);
    default:
      return false;
  }
}

function numberInBounds(s: Schema, v: number): boolean {
  if (typeof s.minimum === "number" && v < s.minimum) return false;
  if (typeof s.maximum === "number" && v > s.maximum) return false;
  if (typeof s.exclusiveMinimum === "number" && v <= s.exclusiveMinimum) return false;
  return true;
}

function validArray(model: Model, s: Schema, v: unknown, depth: number): boolean {
  if (!Array.isArray(v) || v.length < (s.minItems ?? 0)) return false;
  if (Array.isArray(s.prefixItems)) {
    return s.prefixItems.every((p: Schema, i: number) => i >= v.length || valid(model, p, v[i], depth + 1));
  }
  return v.every((item) => valid(model, s.items, item, depth + 1));
}

function validObject(model: Model, s: Schema, v: unknown, depth: number): boolean {
  if (typeof v !== "object" || v === null || Array.isArray(v)) return false;
  const record = v as Record<string, unknown>;
  if (s.patternProperties !== undefined) {
    const patterns = Object.entries<Schema>(s.patternProperties);
    return Object.keys(record).every((key) => {
      const match = patterns.find(([pattern]) => new RegExp(pattern).test(key));
      if (match !== undefined) return valid(model, match[1], record[key], depth + 1);
      return s.additionalProperties !== false;
    });
  }
  const parts = model.objectPartsOf(s);
  if (parts === null) return false;
  for (const prop of parts.required) {
    if (!Object.hasOwn(record, prop)) return false;
  }
  for (const [prop, schema] of parts.props) {
    if (!Object.hasOwn(record, prop)) continue;
    if (isForbidden(schema)) return false;
    if (!valid(model, schema, record[prop], depth + 1)) return false;
  }
  for (const key of Object.keys(record)) {
    if (parts.props.has(key)) continue;
    if (parts.ap === false) return false;
    if (parts.ap !== undefined && !valid(model, parts.ap, record[key], depth + 1)) return false;
  }
  return true;
}

/** The union members of a component, when it is a top-level union (possibly nullable). */
function unionMembers(model: Model, s: Schema): Schema[] | undefined {
  const split = model.splitNull(s);
  if (split.core === undefined || !Array.isArray(split.core.anyOf)) return undefined;
  return split.core.anyOf;
}

export function makeExamples(components: Record<string, Schema>): { examples: Example[]; patterns: number } {
  const model = new Model(components);
  const examples: Example[] = [];
  let patterns = 0;
  const add = (name: string, kind: string, s: Schema, mode: Mode) => {
    const value = sample(model, s, mode, 0);
    if (!valid(model, s, value)) throw new Error(`${name} ${kind} example is not valid`);
    examples.push({ schema: name, rust: model.rustName(name), kind, value });
  };
  for (const name of Object.keys(components).sort()) {
    const s = components[name];
    add(name, "full", s, "full");
    add(name, "nulls", s, "nulls");
    add(name, "required", s, "required");
    const members = unionMembers(model, s);
    if (members !== undefined) {
      members.forEach((member, index) => add(name, `variant-${index}`, member, "full"));
    }
  }
  patterns = countPatterns(components);
  return { examples, patterns };
}

function countPatterns(node: unknown): number {
  if (Array.isArray(node)) return node.reduce((sum: number, item) => sum + countPatterns(item), 0);
  if (node === null || typeof node !== "object") return 0;
  let count = 0;
  for (const [key, value] of Object.entries(node)) {
    if (key === "pattern") count++;
    else count += countPatterns(value);
  }
  return count;
}

function render(examples: Example[]): string {
  return `${JSON.stringify(examples, null, 2)}\n`;
}

function main(): void {
  const check = process.argv.includes("--check");
  const { examples, patterns } = makeExamples(loadComponents());
  const text = render(examples);
  const kinds = new Map<string, number>();
  for (const e of examples) {
    const kind = e.kind.startsWith("variant") ? "variant" : e.kind;
    kinds.set(kind, (kinds.get(kind) ?? 0) + 1);
  }
  if (check) {
    if (readFileSync(OUT_PATH, "utf8") !== text) {
      console.error("examples.json is stale; run: bun crates/api/tests/golden/make.ts");
      process.exit(1);
    }
    console.log(`examples.json matches a fresh run (${examples.length} examples)`);
    return;
  }
  writeFileSync(OUT_PATH, text);
  console.log(`wrote ${examples.length} examples: ${JSON.stringify(Object.fromEntries(kinds))}`);
  console.log(`pattern keywords not checked: ${patterns}`);
}

if (import.meta.main) main();
