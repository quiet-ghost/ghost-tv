import { z } from "zod";
import { contractSchemas } from "./contract-schemas.ts";

/** Where the generated JSON Schema lives; `crates/stream-contract/build.rs` turns it into Rust types. */
export const contractSchemaPath = new URL(
  "../../../../crates/stream-contract/schema/contract.json",
  import.meta.url,
);

/** A JSON Schema node as plain JSON. */
const schemaNode = z.record(z.string(), z.json());
type JsonSchema = z.infer<typeof schemaNode>;
type JsonValue = JsonSchema[string];
const constant = z.object({ const: z.string() });
// Guards, not parses: parsing returns copies, and the walker must rename the document's own nodes.
const isNode = (value: JsonValue | undefined): value is JsonSchema =>
  schemaNode.safeParse(value).success;
const isList = (value: JsonValue | undefined): value is JsonValue[] =>
  z.array(z.json()).safeParse(value).success;

const pascal = (parts: readonly string[]) =>
  parts
    .flatMap((part) => part.split(/[^A-Za-z0-9]+/))
    .filter((word) => word.length > 0)
    .map((word) => word.charAt(0).toUpperCase() + word.slice(1))
    .join("");

/** The discriminator value of a union member, used to name it (`kind`, then `domain`). */
function discriminator(member: JsonSchema): string | null {
  const properties = member["properties"];
  if (!isNode(properties)) return null;
  for (const key of ["kind", "domain"]) {
    const field = constant.safeParse(properties[key]);
    if (field.success) return field.data.const;
  }
  return null;
}

/**
 * Names every anonymous object, union and enum after its path. typify needs a name for each nested type, and stable
 * path names keep regenerated Rust types from shifting.
 */
function nameNested(node: JsonSchema, path: readonly string[]): void {
  const named = node["type"] === "object" || "oneOf" in node || "anyOf" in node || "enum" in node;
  if (named && !("title" in node)) node["title"] = pascal(path);
  for (const [key, value] of Object.entries(node)) {
    if (key === "properties" && isNode(value)) {
      for (const [property, nested] of Object.entries(value))
        if (isNode(nested)) nameNested(nested, [...path, property]);
    } else if ((key === "oneOf" || key === "anyOf") && isList(value)) {
      value.forEach((member, index) => {
        if (isNode(member))
          nameNested(member, [...path, discriminator(member) ?? `Variant${index}`]);
      });
    } else if ((key === "items" || key === "additionalProperties") && isNode(value))
      nameNested(value, [...path, key === "items" ? "Item" : "Value"]);
  }
}

/**
 * One draft-07 document whose `definitions` hold every contract schema. The input side of each schema is exported:
 * it is the wire format both for requests and for the responses the dashboard already parses with the same schemas.
 */
export function exportContract(): string {
  const registry = z.registry<{ id: string }>();
  for (const [id, schema] of Object.entries(contractSchemas)) registry.add(schema, { id });
  const exported = z.toJSONSchema(registry, {
    io: "input",
    target: "draft-7",
    unrepresentable: "throw",
    uri: (id) => `#/definitions/${id}`,
  });
  const definitions: JsonSchema = {};
  for (const id of Object.keys(contractSchemas).toSorted()) {
    const {
      $schema: _schema,
      $id: _id,
      ...definition
    } = schemaNode.parse(JSON.parse(JSON.stringify(exported.schemas[id])));
    nameNested(definition, [id]);
    definition["title"] = id;
    definitions[id] = definition;
  }
  return `${JSON.stringify({ $schema: "http://json-schema.org/draft-07/schema#", definitions }, null, 2)}\n`;
}

if (import.meta.main) {
  const fresh = exportContract();
  const file = Bun.file(contractSchemaPath);
  const current = (await file.exists()) ? await file.text() : null;
  if (process.argv.includes("--check")) {
    if (current !== fresh) {
      console.error(
        "crates/stream-contract/schema/contract.json is out of date with the Zod schemas. Run `bun run contract:generate` and commit the result.",
      );
      process.exit(1);
    }
  } else if (current !== fresh) {
    await Bun.write(contractSchemaPath, fresh);
    console.log("Wrote crates/stream-contract/schema/contract.json");
  }
}
