(function(segmentWords, compareNames, json) {
const SETTINGS_DEFAULTS = { codemode: { mode: "on", inlineBudget: 0 } };
const CODEMODE_TOOL_NAME = "codemode";
const { toCodemodeIdentifier } = (() => {
// How code mode names tools: the identifiers scripts use, and how the names scripts write match tool names.
/**
 * The identifier a script uses for a tool: characters that are not valid in a JavaScript
 * identifier become `_`. `mcp__docs__search` stays as is, `my-tool` becomes `my_tool`.
 */
function toCodemodeIdentifier(name) {
    let identifier = "";
    for (const char of name) {
        const valid = identifier === "" ? /^[A-Za-z_$]$/.test(char) : /^[A-Za-z0-9_$]$/.test(char);
        identifier += valid ? char : "_";
    }
    return identifier === "" ? "_" : identifier;
}
/**
 * A name as code mode compares the names scripts write: lowercase, without punctuation. `Delete-File`, `delete_file`
 * and `deleteFile` compare equal. The sandbox's prelude compares members the same way.
 */
function comparableName(name) {
    return name.toLowerCase().replace(/[^a-z0-9]/g, "");
}
/** The tool `name` names among `tools`: the one of that exact name, else the only one equal to it as a {@link comparableName}. */
function findToolNamed(tools, name) {
    const exact = tools.find((tool) => tool.name === name);
    if (exact !== undefined)
        return exact;
    const wanted = comparableName(name);
    const close = tools.filter((tool) => comparableName(tool.name) === wanted);
    return close.length === 1 ? close[0] : undefined;
}
/**
 * The pending namespace a call's name is under: the longest of `namespaces` that `name` starts with, followed by `__`.
 * The sandbox calls a pending namespace's tool by that namespace's name and the rest as the script wrote it.
 */
function pendingNamespaceOf(name, namespaces) {
    let found;
    for (const namespace of namespaces) {
        if (name.startsWith(`${namespace}__`) && namespace.length > (found?.length ?? -1))
            found = namespace;
    }
    return found;
}

return { toCodemodeIdentifier };
})();
const { describeToolOutput, renderToolSample, resolveSchemaRef } = (() => {
const IDENTIFIER = /^[A-Za-z_$][A-Za-z0-9_$]*$/;
const INDENT = "  ";
/** Largest rendered input type, in characters, before it becomes `unknown`. */
const DEFAULT_INPUT_SCHEMA_MAX_CHARS = 16_000;
/** Local `$ref` expansions per rendered schema, so shared definitions cannot blow up the output. */
const MAX_REF_EXPANSIONS = 32;
/** JSON Schema keywords with a number or string value shown as `@keyword value` property tags. */
const TAG_KEYWORDS = [
    "minimum",
    "exclusiveMinimum",
    "maximum",
    "exclusiveMaximum",
    "multipleOf",
    "minLength",
    "maxLength",
    "pattern",
    "format",
    "minItems",
    "maxItems",
];
/** Tag keywords whose values all hold at once, so only the largest (lower) or smallest (upper) matters. */
const LOWER_BOUNDS = new Set(["minimum", "exclusiveMinimum", "minLength", "minItems"]);
const UPPER_BOUNDS = new Set(["maximum", "exclusiveMaximum", "maxLength", "maxItems"]);
/** Longest property tag; longer ones (large defaults, long patterns) are left out. */
const MAX_TAG_CHARS = 80;
/** Characters that end a `//` comment. */
const LINE_TERMINATORS = /[\r\n\u2028\u2029]/g;
/**
 * Render TypeScript declarations for the script-visible API. Tools become members of
 * `declare const tools`, globals become `declare function` statements, and `ns.member` globals
 * members of `declare const ns`. Descriptions become doc comments; schemas become types.
 */
function renderDeclarations(options) {
    const sections = [];
    const tools = options.tools ?? [];
    if (tools.length > 0) {
        const members = tools.map((tool) => `${docComment(tool.description, INDENT)}${INDENT}${renderToolSignature(tool)}`);
        sections.push(`declare const tools: {\n${members.join("\n")}\n};`);
    }
    const namespaces = new Map();
    for (const global of options.globals ?? []) {
        const dot = global.name.indexOf(".");
        if (dot === -1) {
            sections.push(renderGlobal(`declare function ${global.name}`, global, ""));
            continue;
        }
        const namespace = global.name.slice(0, dot);
        const members = namespaces.get(namespace) ?? [];
        if (members.length === 0)
            namespaces.set(namespace, members);
        members.push(renderGlobal(global.name.slice(dot + 1), global, INDENT));
    }
    for (const [namespace, members] of namespaces) {
        sections.push(`declare const ${namespace}: {\n${members.join("\n")}\n};`);
    }
    return sections.join("\n\n");
}
/**
 * One tool as a member of the `tools` object: `name(args: T): Promise<R>;` with the
 * name as the identifier scripts use. Input types longer than `inputMaxChars` render as `unknown`.
 */
function renderToolSignature(tool, options = {}) {
    const input = tool.inputSchema === undefined
        ? "unknown"
        : schemaToType(tool.inputSchema, { maxChars: options.inputMaxChars ?? DEFAULT_INPUT_SCHEMA_MAX_CHARS });
    return `${toCodemodeIdentifier(tool.name)}(args: ${input}): Promise<${renderToolOutputType(tool.outputSchema)}>;`;
}
/**
 * A tool's sample: the description followed by the tool's declaration. Used for tool
 * listings and `ALL_TOOLS` entries.
 */
function renderToolSample(tool, options = {}) {
    const declaration = `declare const tools: { ${renderToolSignature(tool, options)} };`;
    return `${tool.description?.trim() ?? ""}\n\ncodemode tool declaration:\n\`\`\`ts\n${declaration}\n\`\`\``;
}
/** The type a tool call resolves to: the output schema's type, and `unknown` without a schema. */
function renderToolOutputType(schema) {
    return schema === undefined ? "unknown" : schemaToType(schema);
}
/**
 * What a call of tool `name` resolves to, in one line, or undefined for a string (a tool's text output, which hosts
 * tell the model is the default): the field names of an object
 * (`{ output, exit_code, full_output_path? }`, with object-typed fields one level deep and the values of `const`
 * fields), the field names of each object in a union, the rendered type when it fits on one line, or a pointer to
 * `api()` for anything longer. The full type of a large schema would otherwise be sent with every request (#11501).
 */
function describeToolOutput(name, schema) {
    const type = renderToolOutputType(schema);
    if (type === "string")
        return undefined;
    const fields = schema === undefined ? undefined : (describeFields(schema, schema, 1) ?? describeUnionFields(schema, schema));
    if (fields)
        return `\`${fields}\``;
    if (!type.includes("\n"))
        return `\`${type}\``;
    return `a value; \`await api(${JSON.stringify(name)})\` shows its type`;
}
/**
 * The field names of an object schema, `{ output, exit_code, full_output_path? }`, with the fields of
 * object-typed fields `depth` levels deep: `{ content, structuredContent?: { results } }`, and the
 * value of `const` fields: `{ action: "start", id }`. Undefined for other schemas. Local `$ref`s resolve
 * against `root`.
 */
function describeFields(schema, root, depth) {
    const resolved = followRef(schema, root);
    if (typeof resolved !== "object" || resolved === null)
        return undefined;
    const { type, properties, required } = resolved;
    if (type !== "object" || typeof properties !== "object" || properties === null)
        return undefined;
    const requiredNames = new Set(Array.isArray(required) ? required : []);
    const fields = Object.entries(properties).map(([name, field]) => {
        const constValue = followRef(field, root)?.const;
        const nested = constValue !== undefined
            ? JSON.stringify(constValue)
            : depth > 0
                ? describeFields(field, root, depth - 1)
                : undefined;
        return `${name}${requiredNames.has(name) ? "" : "?"}${nested ? `: ${nested}` : ""}`;
    });
    return `{ ${fields.join(", ")} }`;
}
/** The field names of each variant of an `anyOf`/`oneOf` whose variants are all objects, joined by `|`. */
function describeUnionFields(schema, root) {
    const resolved = followRef(schema, root);
    if (typeof resolved !== "object" || resolved === null)
        return undefined;
    const { anyOf, oneOf } = resolved;
    const variants = anyOf ?? oneOf;
    if (!Array.isArray(variants) || variants.length === 0)
        return undefined;
    const described = variants.map((variant) => describeFields(variant, root, 0));
    return described.every((fields) => fields !== undefined) ? described.join(" | ") : undefined;
}
/**
 * The subschema the local `$ref` chain of `schema` names in `root`, so MCP output schemas that put their models in
 * `$defs` still show field names. Remote, missing, and cyclic references stop at the schema holding them.
 */
function followRef(schema, root) {
    const seen = new Set();
    let current = schema;
    while (typeof current === "object" && current !== null && !seen.has(current)) {
        const ref = current.$ref;
        if (typeof ref !== "string")
            break;
        const target = resolveSchemaRef(ref, root);
        if (target === undefined)
            break;
        seen.add(current);
        current = target;
    }
    return current;
}
function renderGlobal(head, global, indent) {
    if (global.signature !== undefined) {
        return `${docComment(global.description, indent)}${indent}${head}${global.signature};`;
    }
    const input = global.inputSchema === undefined ? "unknown" : schemaToType(global.inputSchema);
    const output = global.outputSchema === undefined ? "unknown" : schemaToType(global.outputSchema);
    return `${docComment(global.description, indent)}${indent}${head}(args: ${input}): Promise<${output}>;`;
}
function docComment(description, indent) {
    const text = description?.trim();
    if (!text)
        return "";
    const lines = text.replaceAll("*/", "*\\/").split(/\r?\n/);
    if (lines.length === 1)
        return `${indent}/** ${lines[0]} */\n`;
    return `${indent}/**\n${lines.map((line) => `${indent} *${line ? ` ${line}` : ""}`).join("\n")}\n${indent} */\n`;
}
function propertyKey(name) {
    return IDENTIFIER.test(name) ? name : JSON.stringify(name);
}
function union(types) {
    const unique = [...new Set(types)];
    if (unique.includes("unknown"))
        return "unknown";
    return unique.length === 0 ? "never" : unique.join(" | ");
}
/**
 * Convert a JSON Schema to a TypeScript type expression: objects on one line (`{ a: string; b?: number; }`) with properties sorted by name,
 * or one property per line with `//` comments when a property has a description or constraints the
 * type cannot express (`// @integer @minimum 1 @default 20`); `Array<T>` for arrays. Local references
 * (`#/$defs/...`, `#/definitions/...`) resolve against `schema`; recursive and remote references
 * render as `unknown`. A result longer than `maxChars` is rendered again without the constraint tags,
 * and renders as `unknown` if it is still too long.
 */
function schemaToType(schema, options = {}) {
    const render = (tags) => toType(schema, { root: schema, resolving: new Set(), expansions: 0, tags });
    const type = render(true);
    if (options.maxChars === undefined || type.length <= options.maxChars)
        return type;
    const untagged = render(false);
    return untagged.length <= options.maxChars ? untagged : "unknown";
}
/**
 * The subschema a local `$ref` (`#`, `#/$defs/Item`) names in `root`, or undefined for remote references and
 * references that name nothing. Pointer segments are URI-decoded and JSON Pointer unescaped (`~1` is `/`, `~0` is `~`).
 */
function resolveSchemaRef(ref, root) {
    if (ref !== "#" && !ref.startsWith("#/"))
        return undefined;
    let current = root;
    for (const segment of ref.slice(2).split("/").filter(Boolean)) {
        let decoded;
        try {
            decoded = decodeURIComponent(segment);
        }
        catch {
            // Schemas come from tools and MCP servers: a malformed escape names nothing instead of failing the caller.
            return undefined;
        }
        const key = decoded.replaceAll("~1", "/").replaceAll("~0", "~");
        if (typeof current !== "object" || current === null || Array.isArray(current) || !(key in current)) {
            return undefined;
        }
        current = current[key];
    }
    if (typeof current === "boolean")
        return current;
    return typeof current === "object" && current !== null && !Array.isArray(current)
        ? current
        : undefined;
}
function toType(schema, context) {
    if (schema === true)
        return "unknown";
    if (schema === false)
        return "never";
    if (typeof schema !== "object" || schema === null || Array.isArray(schema))
        return "unknown";
    if (typeof schema.$ref === "string") {
        const ref = schema.$ref;
        if (context.resolving.has(ref) || context.expansions >= MAX_REF_EXPANSIONS)
            return "unknown";
        const target = resolveSchemaRef(ref, context.root);
        if (target === undefined)
            return "unknown";
        context.expansions++;
        context.resolving.add(ref);
        try {
            return toType(target, context);
        }
        finally {
            context.resolving.delete(ref);
        }
    }
    if ("const" in schema)
        return JSON.stringify(schema.const) ?? "unknown";
    if (Array.isArray(schema.enum))
        return union(schema.enum.map((value) => JSON.stringify(value) ?? "unknown"));
    const variants = Array.isArray(schema.anyOf) ? schema.anyOf : Array.isArray(schema.oneOf) ? schema.oneOf : undefined;
    if (variants)
        return union(variants.map((variant) => toType(variant, context)));
    if (Array.isArray(schema.allOf)) {
        const parts = schema.allOf
            .map((part) => toType(part, context))
            .filter((part) => part !== "unknown");
        return parts.length === 0
            ? "unknown"
            : parts.map((part) => (part.includes(" | ") ? `(${part})` : part)).join(" & ");
    }
    const type = schema.type;
    if (Array.isArray(type))
        return union(type.map((entry) => toType({ ...schema, type: entry }, context)));
    switch (type) {
        case "string":
            return "string";
        case "number":
        case "integer":
            return "number";
        case "boolean":
            return "boolean";
        case "null":
            return "null";
        case "array":
            return arrayType(schema, context);
        case "object":
            return objectType(schema, context);
        case undefined:
            if ("properties" in schema || "additionalProperties" in schema || "required" in schema) {
                return objectType(schema, context);
            }
            if ("items" in schema || "prefixItems" in schema)
                return arrayType(schema, context);
            return "unknown";
        default:
            return "unknown";
    }
}
function arrayType(schema, context) {
    if (schema.items !== undefined && !Array.isArray(schema.items)) {
        return `Array<${toType(schema.items, context)}>`;
    }
    const tuple = Array.isArray(schema.prefixItems)
        ? schema.prefixItems
        : Array.isArray(schema.items)
            ? schema.items
            : [];
    if (tuple.length > 0)
        return `[${tuple.map((item) => toType(item, context)).join(", ")}]`;
    return "unknown[]";
}
function descriptionOf(property) {
    const description = property?.description;
    return typeof description === "string" ? description.trim() : "";
}
/**
 * Constraints of a property that its TypeScript type cannot express, as JSDoc-style tags:
 * `@integer @minimum 1 @maximum 100 @default 20`. Empty when there are none.
 */
function constraintTags(schema) {
    if (typeof schema !== "object" || schema === null || Array.isArray(schema))
        return "";
    const property = schema;
    // Optional fields such as Pydantic's `int | None` keep their constraints in the non-null branch.
    // The branch's constraints apply together with the property's, so both are read.
    const variants = Array.isArray(property.anyOf) ? property.anyOf : property.oneOf;
    const nonNull = Array.isArray(variants)
        ? variants.filter((variant) => variant?.type !== "null")
        : [];
    const branch = nonNull.length === 1 ? nonNull[0] : undefined;
    const branches = typeof branch === "object" && branch !== null && !Array.isArray(branch)
        ? [property, branch]
        : [property];
    // Draft-04 and OpenAPI 3.0 make `minimum`/`maximum` exclusive with a boolean `exclusiveMinimum`/`exclusiveMaximum`.
    const schemas = branches.map((schema) => ({
        ...schema,
        ...(schema.exclusiveMinimum === true ? { minimum: undefined, exclusiveMinimum: schema.minimum } : {}),
        ...(schema.exclusiveMaximum === true ? { maximum: undefined, exclusiveMaximum: schema.maximum } : {}),
    }));
    const tags = [];
    const isInteger = (type) => type === "integer" || (Array.isArray(type) && type.includes("integer"));
    if (schemas.some((schema) => isInteger(schema.type)))
        tags.push("@integer");
    for (const keyword of TAG_KEYWORDS) {
        const values = schemas.map((schema) => schema[keyword]);
        if (LOWER_BOUNDS.has(keyword) || UPPER_BOUNDS.has(keyword)) {
            const numbers = values.filter((value) => typeof value === "number");
            if (numbers.length === 0)
                continue;
            tags.push(`@${keyword} ${LOWER_BOUNDS.has(keyword) ? Math.max(...numbers) : Math.min(...numbers)}`);
            continue;
        }
        for (const value of new Set(values)) {
            if (typeof value === "number" || typeof value === "string")
                tags.push(`@${keyword} ${value}`);
        }
    }
    if (schemas.some((schema) => schema.uniqueItems === true))
        tags.push("@uniqueItems");
    // Annotations, unlike constraints, come from the property itself.
    if (property.default !== undefined && property.default !== null) {
        tags.push(`@default ${JSON.stringify(property.default)}`);
    }
    if (property.deprecated === true)
        tags.push("@deprecated");
    return tags
        .filter((tag) => tag.length <= MAX_TAG_CHARS)
        .map((tag) => tag.replace(LINE_TERMINATORS, (char) => `\\u${char.charCodeAt(0).toString(16).padStart(4, "0")}`))
        .join(" ");
}
function objectType(schema, context) {
    const properties = typeof schema.properties === "object" && schema.properties !== null && !Array.isArray(schema.properties)
        ? schema.properties
        : {};
    const required = new Set(Array.isArray(schema.required) ? schema.required : []);
    const names = Object.keys(properties).sort();
    const members = names.map((name) => {
        const optional = required.has(name) ? "" : "?";
        return `${propertyKey(name)}${optional}: ${toType(properties[name], context)};`;
    });
    const additional = schema.additionalProperties;
    if (additional !== undefined && additional !== false) {
        const type = additional === true ? "unknown" : toType(additional, context);
        members.push(`[key: string]: ${type};`);
    }
    else if (additional === undefined && names.length === 0) {
        members.push("[key: string]: unknown;");
    }
    if (members.length === 0)
        return "{}";
    const comments = names.map((name) => {
        const lines = descriptionOf(properties[name])
            .split(LINE_TERMINATORS)
            .map((line) => line.trim())
            .filter(Boolean);
        const tags = context.tags ? constraintTags(properties[name]) : "";
        return tags ? [...lines, tags] : lines;
    });
    if (!comments.some((comment) => comment.length > 0))
        return `{ ${members.join(" ")} }`;
    const lines = ["{"];
    comments.forEach((comment, index) => {
        for (const line of comment)
            lines.push(`${INDENT}// ${line}`);
        lines.push(`${INDENT}${members[index].replaceAll("\n", `\n${INDENT}`)}`);
    });
    for (const member of members.slice(names.length))
        lines.push(`${INDENT}${member}`);
    lines.push("}");
    return lines.join("\n");
}

return { describeToolOutput, renderToolSample, resolveSchemaRef };
})();
const { rankDocuments, toolSearchText } = (() => {
/**
 * The ranker behind tool discovery: Okapi BM25 over a tool's name, its description and parameters, and its
 * namespace's text, with Unicode word segmentation. Internal to pi-codemode; hosts search through `searchCatalog()`.
 */
/**
 * Okapi BM25 (k1 1.2, b 0.75) over `text`, with the name and the namespace as separate fields: the names of the best
 * matches, best first; ties keep document order.
 * - A tool that matches more of the query's terms, in any field, ranks above one that matches fewer, whatever their
 *   scores: for `screenshot window`, a tool whose description has both words beats `window` whose name has one.
 * - A query term in the name scores more than any number of mentions in the text.
 * - A tool whose whole local name (after the last `__`) is in the query gets a bonus worth one more match of every
 *   query term, so among tools matching as many terms, `peekaboo app` finds `mcp__peekaboo__app` over tools that
 *   only mention the words.
 * - A query that is exactly a tool's name, or its name after a `__`, ranks that tool first, before coverage.
 *
 * Only `text` is length-normalized, so a long name or long namespace instructions do not lower a tool's score.
 * Leave `namespaceText` out when every document shares one namespace: its words would then match every document.
 */
function rankDocuments(query, documents, limit) {
    const queryTerms = new Set(tokenize(query));
    if (queryTerms.size === 0 || documents.length === 0 || limit <= 0)
        return [];
    const indexed = documents.map(indexDocument);
    const averageLength = indexed.reduce((sum, document) => sum + document.textLength, 0) / indexed.length || 1;
    const idf = new Map([...queryTerms].map((term) => {
        const frequency = indexed.filter((document) => document.nameTerms.has(term) || document.textCounts.has(term) || document.namespaceTerms.has(term)).length;
        return [term, Math.log(1 + (indexed.length - frequency + 0.5) / (frequency + 0.5))];
    }));
    const fullNameBonus = [...idf.values()].reduce((sum, value) => sum + value, 0);
    const exactQuery = normalizeName(query);
    const matches = [];
    for (const document of indexed) {
        const norm = K1 * (1 - B + (B * document.textLength) / averageLength);
        let score = 0;
        let covered = 0;
        for (const term of queryTerms) {
            const count = document.textCounts.get(term) ?? 0;
            const weight = (document.nameTerms.has(term) ? NAME_WEIGHT : 0) +
                (document.namespaceTerms.has(term) ? NAMESPACE_WEIGHT : 0) +
                (count * (K1 + 1)) / (count + norm);
            if (weight > 0)
                covered++;
            score += idf.get(term) * weight;
        }
        if (score === 0)
            continue;
        const local = document.localNameTerms;
        if (local.length > 0 && local.every((term) => queryTerms.has(term)))
            score += fullNameBonus;
        matches.push({ name: document.name, score, covered, exact: isExactNameQuery(exactQuery, document.name) });
    }
    return matches
        .sort((left, right) => Number(right.exact) - Number(left.exact) || right.covered - left.covered || right.score - left.score)
        .slice(0, limit)
        .map((match) => match.name);
}
const K1 = 1.2;
const B = 0.75;
/**
 * A query term in the name counts this many times its IDF. The text part of a term is at most `K1 + 1` (2.2) times
 * its IDF and about 1 for a single mention, so a name match beats any number of mentions in the text.
 */
const NAME_WEIGHT = 3;
/**
 * A query term in the namespace text counts this many times its IDF. Every tool of the namespace shares it, so it helps
 * find the namespace but not the tool in it.
 */
const NAMESPACE_WEIGHT = 0.5;
function indexDocument(document) {
    const textCounts = new Map();
    for (const term of tokenize(document.text))
        textCounts.set(term, (textCounts.get(term) ?? 0) + 1);
    const segments = document.name.split("__");
    return {
        name: document.name,
        nameTerms: new Set(tokenize(document.name)),
        localNameTerms: [...new Set(tokenize(segments[segments.length - 1]))],
        textCounts,
        textLength: [...textCounts.values()].reduce((sum, count) => sum + count, 0),
        namespaceTerms: new Set(tokenize(document.namespaceText ?? "")),
    };
}
const wordSegmenter = { segment: (text) => segmentWords(text).map(segment => ({ segment, isWordLike: true })) };
const STOP_WORDS = new Set([
    "a",
    "an",
    "and",
    "are",
    "as",
    "at",
    "be",
    "by",
    "for",
    "from",
    "in",
    "is",
    "it",
    "of",
    "on",
    "or",
    "that",
    "the",
    "this",
    "to",
    "with",
]);
/** Unicode word segmentation with identifier boundaries and English stop words/singular forms. */
function tokenize(text) {
    const normalized = text
        .normalize("NFC")
        .replace(/([a-z0-9])([A-Z])/g, "$1 $2")
        .replace(/([A-Z]+)([A-Z][a-z])/g, "$1 $2")
        .toLowerCase()
        .replace(/[^\p{L}\p{M}\p{N}]+/gu, " ");
    // The segmenter costs about 15 times a split. Plain ASCII splits into the same words at spaces, so only other
    // text, such as Chinese written without spaces, goes through it.
    const words = /^[a-z0-9 ]*$/.test(normalized)
        ? normalized.split(" ")
        : Array.from(wordSegmenter.segment(normalized), (segment) => (segment.isWordLike ? segment.segment : ""));
    return words
        .filter((word) => word.length > 0 && !STOP_WORDS.has(word))
        .map((word) => (/^[a-z0-9]+$/.test(word) ? stem(word) : word));
}
/** Naive singular form, so `issues` matches `issue` and `searches` matches `search`. */
function stem(term) {
    if (term.length > 4 && term.endsWith("ies"))
        return `${term.slice(0, -3)}y`;
    if (term.length > 4 && /(ches|shes|sses|xes|zes)$/.test(term))
        return term.slice(0, -2);
    if (term.length > 3 && term.endsWith("s") && !term.endsWith("ss"))
        return term.slice(0, -1);
    return term;
}
/** Lowercase with characters invalid in script identifiers as `_`, so `dev-radius` matches `dev_radius`. */
function normalizeName(name) {
    return name
        .trim()
        .toLowerCase()
        .replace(/[^a-z0-9_$]/g, "_");
}
/**
 * Whether the whole query is the tool's name: its full name or a suffix after a `__` separator, so `thread_read` and
 * `app__thread_read` both name `mcp__app__thread_read`.
 */
function isExactNameQuery(query, name) {
    const normalized = normalizeName(name);
    return normalized === query || normalized.endsWith(`__${query}`);
}
/**
 * Search text of a tool: its description and its parameters' names and descriptions, following local `$ref`s. The
 * ranker reads the name from the document's `name`.
 */
function toolSearchText(tool) {
    const parts = [tool.description ?? ""];
    schemaText(tool.inputSchema, tool.inputSchema, parts, new Set([tool.inputSchema]));
    return parts.filter((part) => part.trim() !== "").join(" ");
}
function isObject(value) {
    return typeof value === "object" && value !== null && !Array.isArray(value);
}
/**
 * Schema descriptions and property names, recursively, following local `$ref`s into `root`. `seen` holds the
 * subschemas already reached through a reference, so recursive and shared definitions are read once, and
 * definitions no property references are not read.
 */
function schemaText(schema, root, parts, seen) {
    if (!isObject(schema))
        return;
    if (typeof schema.$ref === "string") {
        const target = resolveSchemaRef(schema.$ref, root);
        if (isObject(target) && !seen.has(target)) {
            seen.add(target);
            schemaText(target, root, parts, seen);
        }
    }
    if (typeof schema.description === "string")
        parts.push(schema.description);
    if (isObject(schema.properties)) {
        for (const [name, property] of Object.entries(schema.properties)) {
            parts.push(name);
            schemaText(property, root, parts, seen);
        }
    }
    schemaText(schema.items, root, parts, seen);
    for (const key of ["anyOf", "oneOf", "allOf"]) {
        const variants = schema[key];
        if (Array.isArray(variants))
            for (const variant of variants)
                schemaText(variant, root, parts, seen);
    }
}

return { rankDocuments, toolSearchText };
})();
const { codemodeSection, discover, namedNamespaces, DISCOVERY_GLOBALS } = (() => {
/**
 * Tool discovery for code mode hosts: what the model is told up front (the tool's description and the `codemode`
 * prompt section listing namespaces), and the answers of the discovery globals and of a host's tool search over one
 * catalog of tools and namespaces. `api(...)` is the one scripts are told about; `searchTools()`, `describeTool()`
 * and `describeNamespace()` keep answering for scripts written against them.
 *
 * `api()` answers in compact TypeScript: one line per type, parameter notes as `/* ... *\/` comments, the first
 * sentence of a description in lists and the whole description when a tool is asked for by name. A namespace too
 * large to show whole is shown as an index of its tool names.
 */
/** The discovery globals {@link discover} answers, called with spread arguments. */
const DISCOVERY_GLOBALS = ["api", "searchTools", "describeTool", "describeNamespace"];
/** Results of `searchTools()` unless it says `limit`. */
const DEFAULT_SEARCH_LIMIT = 8;
/** Answer a call of discovery global `global` with the script's arguments `args`. Throws for invalid arguments. */
function discover(catalog, global, args) {
    switch (global) {
        case "api":
            return answerApi(catalog, args.flat());
        case "searchTools":
            return searchTools(catalog, args);
        case "describeTool":
            return describeTool(catalog, args[0]);
        case "describeNamespace":
            return describeNamespace(catalog, args[0]);
    }
}
/**
 * The code mode tool's description, the same for every conversation: the script environment and `api()`. Hosts
 * append their extras (the `models` API, a docs path) and list the tools in the `codemode` prompt section
 * ({@link codemodeSection}).
 */
const CODEMODE_DESCRIPTION = `Run JavaScript in a sandbox: the input is the raw body of an async function (not JSON, no code fence). Tools are \`await tools.<name>(args)\`: the tools you are offered, and the tools and namespaces in the \`codemode\` section. Calls resolve to JSON values, or text for tools without an output type, and reject on failure, unless a tool with an output type resolves with a value reporting it (check its fields). Only what you \`return\` or \`text()\` comes back, so filter, join and count inside the script.
Before first use, \`return await api(...)\` shows APIs: a namespace (signatures, or its tool names when it is large), tools by name (with their whole documentation), or \`{ query: "what you want to do", namespace? }\` to search. Ask for everything you need in one call; "…" marks text cut short.
Also: \`console.log()\`, \`image(dataUrlOrImageBlock)\`, \`exit()\`, \`store(key, value)\`/\`load(key)\` across calls, an optional first line \`// @options: {"max_output_tokens": 10000, "timeout_ms": 60000}\`.`;
/** How a pending namespace without listed tools is marked where it is listed: what a script can do about it. */
const PENDING_NOTE = "connecting: its tools are not listed yet; a call to one by name waits for it";
/** Characters per token when estimating the cost of a declaration in the `codemode` section. */
const CHARS_PER_TOKEN = 4;
/**
 * Characters of the namespace lines together. Descriptions shrink evenly to fit, as the coding agent's MCP server list
 * does, so hundreds of namespaces do not flood the prompt; names are always listed.
 */
const NAMESPACE_LINES_CHARS = 4096;
/**
 * The `codemode` prompt section: the names of the catalog's tools without a namespace, then the catalog's namespaces
 * by name, one line each with its description. Declarations follow (tools without a namespace first, then each
 * namespace's under its line) as far as `budget` (estimated tokens) allows, and always for the tools in `inline`; a
 * tool shown with its declaration is not named. Hosts pick the tools and namespaces; `undefined` when there are none.
 */
function codemodeSection(catalog, budget, inline = new Set()) {
    if (catalog.tools.length === 0 && catalog.namespaces.length === 0)
        return undefined;
    const namespaces = [...catalog.namespaces].sort((a, b) => compareNames(a.name, b.name));
    const ungrouped = [];
    const groups = new Map(namespaces.map((namespace) => [namespace.name, []]));
    for (const tool of catalog.tools) {
        const id = toCodemodeIdentifier(tool.name);
        const heading = id === tool.name ? `### \`${id}\`` : `### \`${id}\` (\`${tool.name}\`)`;
        const text = `${heading}\n${renderToolSample(tool).trim()}`;
        const group = (tool.namespace === undefined ? undefined : groups.get(tool.namespace)) ?? ungrouped;
        group.push({ name: tool.name, text, cost: Math.ceil(text.length / CHARS_PER_TOKEN) });
    }
    const budgeted = [ungrouped, ...groups.values()].map((entries) => entries.filter(({ name }) => !inline.has(name)));
    const shown = new Set([...selectDeclarations(budgeted, budget), ...inline]);
    const declarations = (entries) => entries.filter(({ name }) => shown.has(name)).map(({ text }) => `\n${text}\n`);
    const lines = declarations(ungrouped);
    const unlisted = ungrouped.filter(({ name }) => !shown.has(name));
    if (unlisted.length > 0) {
        lines.push(`Tools scripts can call: ${unlisted.map(({ name }) => toCodemodeIdentifier(name)).join(", ")}`);
    }
    if (namespaces.length > 0)
        lines.push('Namespaces of tools scripts can call; a namespace is not a tool, api("<namespace>") shows its tools:');
    const heads = namespaces.map((namespace) => isConnecting(namespace, groups.get(namespace.name)) ? `${namespace.name} (${PENDING_NOTE})` : namespace.name);
    // Each description also takes a ": " separator.
    const names = heads.reduce((chars, head) => chars + head.length + 3, 0);
    const perLine = Math.floor((NAMESPACE_LINES_CHARS - names) / Math.max(namespaces.length, 1)) - 2;
    namespaces.forEach((namespace, index) => {
        const whole = namespace.description?.trim().replace(/\s+/g, " ") ?? "";
        const summary = whole.length <= perLine ? whole : perLine > 1 ? `${whole.slice(0, perLine - 1).trimEnd()}…` : "";
        lines.push(`- ${heads[index]}${summary ? `: ${summary}` : ""}`, ...declarations(groups.get(namespace.name)));
    });
    return lines.join("\n");
}
/** Whether a namespace shows as connecting: it is pending and none of its tools are there yet. */
function isConnecting(namespace, tools) {
    return namespace.pending === true && tools.length === 0;
}
/**
 * The namespaces a discovery call names, for a host to wait for those still pending before it answers: a namespace or
 * a namespace's tool by name (`api("blender")`, `api("blender.render")`, `describeTool("mcp__blender__render")`), or
 * the namespace of a search within one. A search across namespaces names none: it answers from what is there, listing
 * the connecting namespaces it could not search.
 */
function namedNamespaces(catalog, global, args) {
    const named = new Set();
    const byName = (name) => {
        if (typeof name !== "string")
            return;
        const wanted = looseName(name);
        for (const namespace of catalog.namespaces) {
            const aliases = [namespace.name, ...(namespace.aliases ?? [])].map(looseName);
            if (aliases.some((alias) => wanted === alias || wanted.startsWith(`${alias}__`)))
                named.add(namespace);
        }
    };
    const [first, second] = args;
    switch (global) {
        case "api":
            for (const arg of args.flat()) {
                if (isObject(arg))
                    byName(arg.namespace);
                else
                    byName(arg);
            }
            break;
        case "searchTools":
            if (isObject(second))
                byName(second.namespace);
            break;
        case "describeTool":
        case "describeNamespace":
            byName(first);
            break;
    }
    return [...named];
}
/**
 * What the tools the model is offered resolve to in scripts, in one line, for hosts whose tool declarations do not say
 * it: ``In scripts, the tools you are offered resolve to text, except: `tools.bash()` to `{ output, exit_code }`.``
 * Without it, models guess (a string, the page a direct call shows) and spend a script finding out. Tools that resolve
 * to their text are left out, so a host with text tools only pays nothing; tools whose results look the same (the
 * MCP tools of servers without output schemas) share one entry. `undefined` when every tool resolves to text.
 */
function offeredToolsLine(tools) {
    const callsByShape = new Map();
    for (const tool of tools) {
        const shape = describeToolOutput(tool.name, tool.outputSchema);
        if (shape === undefined)
            continue;
        const calls = callsByShape.get(shape) ?? [];
        if (calls.length === 0)
            callsByShape.set(shape, calls);
        calls.push(`\`tools.${toCodemodeIdentifier(tool.name)}()\``);
    }
    if (callsByShape.size === 0)
        return undefined;
    const entries = [...callsByShape].map(([shape, calls]) => `${calls.join(", ")} to ${shape}`);
    return `In scripts, the tools you are offered resolve to text, except: ${entries.join("; ")}.`;
}
/**
 * The declarations that fit the budget: in each round every group (tools without a namespace first, then namespaces
 * by name) places its cheapest remaining tool; a group whose next tool does not fit drops out while the others
 * continue. Every namespace is represented before any namespace is complete.
 */
function selectDeclarations(groups, budget) {
    const queues = groups.map((entries) => [...entries].sort((a, b) => a.cost - b.cost));
    const shown = new Set();
    let remaining = budget;
    let active = queues.filter((queue) => queue.length > 0);
    while (active.length > 0) {
        active = active.filter((queue) => {
            const next = queue[0];
            if (next.cost > remaining)
                return false;
            remaining -= next.cost;
            shown.add(next.name);
            queue.shift();
            return queue.length > 0;
        });
    }
    return shown;
}
function isObject(value) {
    return typeof value === "object" && value !== null && !Array.isArray(value);
}
/** `searchTools(query, { limit?, namespace? })`: the best matches, each with its declaration. */
function searchTools(catalog, args) {
    const [query, options] = args;
    if (typeof query !== "string")
        throw new Error("searchTools() expects a query string");
    const limit = options?.limit ?? DEFAULT_SEARCH_LIMIT;
    if (typeof limit !== "number" || !Number.isInteger(limit) || limit <= 0) {
        throw new Error("searchTools() limit must be a positive integer");
    }
    const namespace = options?.namespace;
    if (namespace !== undefined && namespace !== null && typeof namespace !== "string") {
        throw new Error("searchTools() namespace must be a string");
    }
    return searchCatalog(catalog, query, limit, namespace ? findNamespaces(catalog, namespace) : undefined).map((tool) => ({
        name: toCodemodeIdentifier(tool.name),
        description: renderToolSample(tool),
    }));
}
/** `describeTool(name)`: the tool's declaration, or undefined. */
function describeTool(catalog, name) {
    if (typeof name !== "string")
        throw new Error("describeTool() expects a tool name");
    const tool = catalog.tools.find((candidate) => candidate.name === name || toCodemodeIdentifier(candidate.name) === name);
    return tool === undefined ? undefined : renderToolSample(tool);
}
/** `describeNamespace(name)`: the namespace with its instructions and the identifiers of its tools, or undefined. */
function describeNamespace(catalog, name) {
    if (typeof name !== "string")
        throw new Error("describeNamespace() expects a namespace name");
    const id = toCodemodeIdentifier(name);
    const namespace = catalog.namespaces.find((candidate) => [candidate.name, ...(candidate.aliases ?? [])].some((alias) => alias === name || toCodemodeIdentifier(alias) === id));
    if (namespace === undefined)
        return undefined;
    return {
        name: namespace.name,
        ...(namespace.description ? { description: namespace.description } : {}),
        ...(namespace.instructions ? { instructions: namespace.instructions } : {}),
        tools: toolsOf(catalog, namespace).map((tool) => toCodemodeIdentifier(tool.name)),
    };
}
/**
 * The `limit` best matches for `query` among the catalog's tools, best first (BM25 over names, descriptions,
 * parameters and namespace text), among the tools of `within` when given. Within one namespace its text is left out:
 * every candidate shares it, so its words would match every tool instead of telling them apart. A host's own tool
 * search (`tool_search`) ranks with it, as `searchTools()` and `api()` do.
 */
function searchCatalog(catalog, query, limit, within) {
    const namespaces = new Map(catalog.namespaces.map((namespace) => [namespace.name, namespace]));
    const pool = within === undefined
        ? catalog.tools
        : catalog.tools.filter((tool) => within.some((namespace) => namespace.name === tool.namespace));
    const documents = pool.map((tool) => {
        const namespace = within === undefined && tool.namespace !== undefined ? namespaces.get(tool.namespace) : undefined;
        return {
            name: tool.name,
            text: toolSearchText(tool),
            ...(namespace === undefined
                ? {}
                : {
                    namespaceText: [namespace.name, namespace.description ?? "", namespace.instructions ?? ""].join(" "),
                }),
        };
    });
    return rankDocuments(query, documents, limit).map((name) => pool.find((tool) => tool.name === name));
}
function toolsOf(catalog, namespace) {
    return catalog.tools.filter((tool) => tool.namespace === namespace.name);
}
/**
 * A name as models write it: lowercase, `.` and `/` as `__`, other characters invalid in identifiers as `_`, without
 * a leading `mcp__`. `GitHub`, `mcp__github` and `github` are one name; `github.get_me` is `github__get_me`.
 */
function looseName(name) {
    return toCodemodeIdentifier(name.trim().replace(/[./]/g, "__"))
        .toLowerCase()
        .replace(/^mcp__/, "");
}
/** The namespaces `name` names, in any spelling (see {@link looseName}), by their name or an alias. */
function findNamespaces(catalog, name) {
    const wanted = looseName(name);
    return catalog.namespaces.filter((namespace) => [namespace.name, ...(namespace.aliases ?? [])].some((alias) => looseName(alias) === wanted));
}
/** Tools a bare name may mean (`get_me` for `mcp__github__get_me`) are listed up to this many. */
const MAX_NAME_MATCHES = 5;
/**
 * The tools `name` names: the tool it names by its full name in any spelling (`notes.list` for `notes__list`, the tool
 * `tools.notes.list()` calls); else every tool it names with its namespace in front (`billing.list_invoices` for
 * `list_invoices` in namespace `billing`); else tools whose name ends in `__<name>` (`get_me` for
 * `mcp__github__get_me`), so a spelling that fits several tools shows them all.
 */
function findTools(catalog, name) {
    const wanted = looseName(name);
    const named = catalog.tools.filter((tool) => looseName(tool.name) === wanted);
    if (named.length > 0)
        return named;
    const prefixed = catalog.tools.filter((tool) => tool.namespace !== undefined && wanted === `${looseName(tool.namespace)}__${looseName(tool.name)}`);
    if (prefixed.length > 0)
        return prefixed;
    return catalog.tools.filter((tool) => looseName(tool.name).endsWith(`__${wanted}`)).slice(0, MAX_NAME_MATCHES);
}
/** Results of an `api()` search unless it says `limit`. */
const API_SEARCH_LIMIT = 6;
/** Search results after this many are one line each. */
const FULL_SEARCH_HITS = 2;
/** A namespace whose signatures are longer than this many characters is shown as an index of its tool names. */
const NAMESPACE_BUDGET = 6000;
/** Namespace instructions longer than this are not shown in answers. */
const INSTRUCTIONS_CHARS = 400;
/**
 * `api(...args)`: each argument is a namespace (its signatures, or an index of its tools when large), a tool by name
 * (its whole documentation), `{ query, namespace?, limit? }` (a search), `{ namespace }` (the namespace), or a string
 * that names nothing (a search for it). Names may be written in any spelling (see {@link looseName}).
 */
function answerApi(catalog, args) {
    const answer = new Answer(catalog);
    for (const arg of args) {
        if (isObject(arg)) {
            const query = typeof arg.query === "string" ? arg.query.trim() : "";
            const namespace = typeof arg.namespace === "string" ? arg.namespace : undefined;
            const limit = typeof arg.limit === "number" && arg.limit > 0 ? Math.ceil(arg.limit) : API_SEARCH_LIMIT;
            if (query !== "")
                answer.search(query, namespace, limit);
            else if (namespace !== undefined)
                answer.namespace(namespace);
            else
                answer.line("// api() takes tool and namespace names, { query, namespace?, limit? } and { namespace }");
            continue;
        }
        const name = String(arg);
        const namespaces = findNamespaces(catalog, name);
        if (namespaces.length > 0) {
            for (const namespace of namespaces)
                answer.namespaceView(namespace);
            continue;
        }
        const tools = findTools(catalog, name);
        if (tools.length > 0)
            answer.tools(tools);
        else {
            answer.line(`// no namespace or tool named "${name}"; searching instead`);
            answer.search(name, undefined, API_SEARCH_LIMIT);
        }
    }
    return answer.text();
}
/** A search hit's description up to this many characters is shown whole. */
const HIT_DESCRIPTION_CHARS = 600;
/** One `api()` answer: its blocks, the namespace headers already shown, and the named types it declares. */
class Answer {
    catalog;
    blocks = [];
    headers = new Set();
    types = new TypeWriter();
    constructor(catalog) {
        this.catalog = catalog;
    }
    line(text) {
        this.blocks.push(text);
    }
    namespace(name) {
        const namespaces = findNamespaces(this.catalog, name);
        if (namespaces.length === 0)
            this.line(`// no namespace named "${name}"`);
        for (const namespace of namespaces)
            this.namespaceView(namespace);
    }
    /** A namespace: whole documentation when it fits the budget, else its signatures, else an index of its tools. */
    namespaceView(namespace) {
        if (this.fitting(namespace, "full") || this.fitting(namespace, "summary"))
            return;
        const tools = toolsOf(this.catalog, namespace);
        const header = this.header(namespace.name);
        const prefix = `${namespace.name}__`;
        const names = tools.map((tool) => (tool.name.startsWith(prefix) ? tool.name.slice(prefix.length) : tool.name));
        // Spelled out, since models read `api("x", ...)` as a namespace followed by a tool, or by arguments.
        const called = tools.every((tool) => tool.name.startsWith(prefix))
            ? `, called as tools.${toCodemodeIdentifier(prefix)}<name>(args)`
            : "";
        const examples = names.slice(0, 2).map((name) => JSON.stringify(name));
        this.blocks.push([
            header,
            `// ${tools.length} tools${called}. Signatures, several names at once: api(${examples.join(", ")}); ` +
                `search: api({ query: "what you want to do", namespace: "${namespace.name}" }).`,
            names.join(", "),
        ]
            .filter(Boolean)
            .join("\n"));
    }
    /** Adds the namespace's tools at `detail` when they fit the budget; whether they did. */
    fitting(namespace, detail) {
        const types = this.types.fork();
        const shown = this.headers.has(namespace.name);
        const tools = toolsOf(this.catalog, namespace).map((tool) => signature(tool, detail, types));
        const text = [this.header(namespace.name), ...tools].filter(Boolean).join("\n");
        if (text.length > NAMESPACE_BUDGET) {
            if (!shown)
                this.headers.delete(namespace.name);
            return false;
        }
        this.types.adopt(types);
        this.blocks.push(text);
        return true;
    }
    /** Tools asked for by name, with their whole documentation, under their namespaces' headers. */
    tools(tools) {
        this.blocks.push(tools
            .map((tool) => [this.header(tool.namespace), signature(tool, "full", this.types)].filter(Boolean).join("\n"))
            .join("\n"));
    }
    /**
     * The best matches: the first few as signatures, the rest one line each. Within namespaces small enough to show
     * whole, the namespaces with their whole documentation instead: as cheap, and a first sentence can leave out what a
     * call must get right.
     */
    search(query, namespace, limit) {
        const within = namespace === undefined ? undefined : findNamespaces(this.catalog, namespace);
        if (within !== undefined && within.length > 0) {
            const answer = new Answer(this.catalog);
            if (within.every((candidate) => answer.fitting(candidate, "full"))) {
                for (const candidate of within)
                    this.fitting(candidate, "full");
                return;
            }
        }
        const where = namespace === undefined ? "" : ` in ${namespace}`;
        const found = within?.length === 0 || query === "" ? [] : searchCatalog(this.catalog, query, limit, within);
        if (found.length === 0) {
            this.line(within?.length === 0 ? `// no namespace named "${namespace}"` : `// nothing matches "${query}"${where}`);
            if (within?.length !== 0)
                this.unsearched(within);
            return;
        }
        const lines = [`// best matches for "${query}"${where}`];
        for (const [index, tool] of found.entries()) {
            const header = index < FULL_SEARCH_HITS ? this.header(tool.namespace) : "";
            if (header !== "")
                lines.push(header);
            lines.push(index < FULL_SEARCH_HITS ? signature(tool, "hit", this.types) : brief(tool));
        }
        if (found.length > FULL_SEARCH_HITS)
            lines.push(`// full signatures: api("<name>")`);
        this.blocks.push(lines.join("\n"));
        this.unsearched(within);
    }
    /** The connecting namespaces a search could not search, among `within` or all. */
    unsearched(within) {
        const connecting = (within ?? this.catalog.namespaces).filter((namespace) => isConnecting(namespace, toolsOf(this.catalog, namespace)));
        if (connecting.length === 0)
            return;
        const names = connecting.map((namespace) => namespace.name).join(", ");
        this.line(`// not searched, still connecting: ${names}; look again in a later script, or call a tool by name`);
    }
    /**
     * `// <namespace>` and its instructions, the first time the answer mentions the namespace; else empty. Long
     * instructions are left to `describeNamespace()`.
     */
    header(name) {
        if (name === undefined || this.headers.has(name))
            return "";
        this.headers.add(name);
        const namespace = this.catalog.namespaces.find((candidate) => candidate.name === name);
        const connecting = namespace !== undefined && isConnecting(namespace, toolsOf(this.catalog, namespace));
        const title = connecting ? `// ${name} (${PENDING_NOTE})` : `// ${name}`;
        const text = namespace?.instructions?.replace(/\s+/g, " ").trim();
        if (!text)
            return title;
        if (text.length > INSTRUCTIONS_CHARS)
            return `${title} (instructions: describeNamespace("${name}"))`;
        return `${title}\n// ${comment(text)}`;
    }
    text() {
        return [...this.types.declarations(), ...this.blocks].join("\n\n");
    }
}
/**
 * A tool as `api()` shows it: its description as comments, then `tools.<id>(args: T): Promise<R>;`. A summary shows
 * the description's first sentence, marked `…` when there is more, and outputs two levels deep; a hit shows a short
 * description whole.
 */
function signature(tool, detail, types) {
    const description = tool.description?.trim() ?? "";
    const first = firstSentence(description);
    const whole = detail === "full" || (detail === "hit" && description.length <= HIT_DESCRIPTION_CHARS);
    const lines = whole ? description.split(/\r?\n/) : [first.length < description.length ? `${first} …` : first];
    const typeDetail = detail === "full" ? "full" : "summary";
    const input = tool.inputSchema === undefined ? "unknown" : types.render(tool.inputSchema, typeDetail, "input");
    const output = tool.outputSchema === undefined ? "unknown" : types.render(tool.outputSchema, typeDetail, "output");
    return [
        ...lines.filter((line) => line.trim() !== "").map((line) => `// ${comment(line)}`),
        `tools.${toCodemodeIdentifier(tool.name)}(args: ${input}): Promise<${output}>;`,
    ].join("\n");
}
/** A search hit past the first few: `name(a, b?) — summary`. */
function brief(tool) {
    const schema = isObject(tool.inputSchema) ? tool.inputSchema : {};
    const required = new Set(Array.isArray(schema.required) ? schema.required : []);
    const params = Object.keys(isObject(schema.properties) ? schema.properties : {}).map((name) => required.has(name) ? name : `${name}?`);
    return `${toCodemodeIdentifier(tool.name)}(${params.join(", ")}) — ${firstSentence(tool.description?.trim() ?? "")}`;
}
/** The first sentence: up to the first period followed by whitespace, or the first line. "e.g." does not end it. */
function firstSentence(text) {
    return (/^(?:[^.\n]|\.(?=\S))*\.?/.exec(text)?.[0] ?? text).trim();
}
/** Text that cannot end a comment it is put in. */
function comment(text) {
    return text.replaceAll("*/", "*\\/");
}
/** Characters of a parameter note in a summary. */
const NOTE_CHARS = 120;
/** Levels of an output type a summary shows before `{…}`. */
const OUTLINE_DEPTH = 2;
/** Local `$ref` expansions per rendered schema, so shared definitions cannot blow up the output. */
const MAX_REF_EXPANSIONS = 32;
const IDENTIFIER = /^[A-Za-z_$][A-Za-z0-9_$]*$/;
/**
 * Renders schemas as one-line TypeScript types for one answer. A nested object schema with a `title` is declared once
 * per answer as `type <Title> = {...}` and named where it is used; a different schema under a title already declared
 * is written out.
 */
class TypeWriter {
    /** Titled types declared so far, with the notes they were drawn with. */
    named = new Map();
    /** A copy whose declarations can be kept with {@link adopt} or dropped. */
    fork() {
        const copy = new TypeWriter();
        copy.named = new Map(this.named);
        return copy;
    }
    adopt(other) {
        this.named = other.named;
    }
    declarations() {
        return [...this.named].map(([name, { text }]) => `type ${name} = ${text};`);
    }
    /** Inputs show parameter notes; outputs show field notes only in full, and summaries outline them. */
    render(schema, detail, role) {
        const context = {
            root: schema,
            resolving: new Set(),
            expansions: 0,
            notes: role === "input" ? (detail === "full" ? "whole" : "short") : detail === "full" ? "whole" : "none",
            depthLimit: role === "output" && detail === "summary" ? OUTLINE_DEPTH : Number.POSITIVE_INFINITY,
        };
        return this.type(schema, 0, context);
    }
    type(schema, depth, context) {
        if (schema === true || schema === undefined)
            return "unknown";
        if (schema === false)
            return "never";
        if (!isObject(schema))
            return "unknown";
        if (typeof schema.$ref === "string")
            return this.reference(schema.$ref, depth, context);
        if ("const" in schema)
            return JSON.stringify(schema.const) ?? "unknown";
        if (Array.isArray(schema.enum))
            return union(schema.enum.map((value) => JSON.stringify(value) ?? "unknown"));
        const variants = Array.isArray(schema.anyOf)
            ? schema.anyOf
            : Array.isArray(schema.oneOf)
                ? schema.oneOf
                : undefined;
        if (variants !== undefined)
            return union(variants.map((variant) => this.type(variant, depth, context)));
        if (Array.isArray(schema.allOf)) {
            const parts = schema.allOf.map((part) => this.type(part, depth, context)).filter((part) => part !== "unknown");
            return parts.length === 0
                ? "unknown"
                : parts.map((part) => (part.includes(" | ") ? `(${part})` : part)).join(" & ");
        }
        const type = schema.type;
        if (Array.isArray(type))
            return union(type.map((entry) => this.type({ ...schema, type: entry }, depth, context)));
        switch (type) {
            case "string":
                return "string";
            case "number":
            case "integer":
                return "number";
            case "boolean":
                return "boolean";
            case "null":
                return "null";
            case "array": {
                const item = this.type(Array.isArray(schema.items) ? undefined : schema.items, depth, context);
                return isCompound(item) ? `(${item})[]` : `${item}[]`;
            }
            case "object":
                return this.object(schema, depth, context);
            case undefined:
                if (isObject(schema.properties) || "additionalProperties" in schema)
                    return this.object(schema, depth, context);
                if ("items" in schema)
                    return this.type({ ...schema, type: "array" }, depth, context);
                return "unknown";
            default:
                return "unknown";
        }
    }
    reference(ref, depth, context) {
        if (context.resolving.has(ref) || context.expansions >= MAX_REF_EXPANSIONS)
            return "unknown";
        const target = resolveSchemaRef(ref, context.root);
        if (target === undefined)
            return "unknown";
        context.expansions++;
        context.resolving.add(ref);
        try {
            return this.type(target, depth, context);
        }
        finally {
            context.resolving.delete(ref);
        }
    }
    object(schema, depth, context) {
        const properties = isObject(schema.properties) ? Object.entries(schema.properties) : [];
        if (properties.length === 0) {
            const additional = schema.additionalProperties;
            if (isObject(additional))
                return `Record<string, ${this.type(additional, depth + 1, context)}>`;
            return isObject(schema.properties) && additional !== true ? "{}" : "object";
        }
        if (depth >= context.depthLimit)
            return "{…}";
        // A titled type is declared once, drawn whole; an outline cuts it at a depth that depends on where it is used,
        // and a use with other notes than its declaration's is written out, so no use shows another's detail.
        const title = depth > 0 &&
            context.depthLimit === Number.POSITIVE_INFINITY &&
            typeof schema.title === "string" &&
            IDENTIFIER.test(schema.title)
            ? schema.title
            : undefined;
        const declared = title === undefined ? undefined : this.named.get(title);
        if (declared?.schema === schema && declared.notes === context.notes)
            return title;
        const required = new Set(Array.isArray(schema.required) ? schema.required : []);
        const members = properties.map(([name, property]) => {
            const key = IDENTIFIER.test(name) ? name : JSON.stringify(name);
            const optional = required.has(name) ? "" : "?";
            return `${key}${optional}: ${this.type(property, depth + 1, context)}${note(property, context)}`;
        });
        const text = `{ ${members.join("; ")} }`;
        if (title === undefined || declared !== undefined)
            return text;
        this.named.set(title, { schema, notes: context.notes, text });
        return title;
    }
}
/** A property's description as ` /* note *\/`, cut to {@link NOTE_CHARS} in summaries. */
function note(property, context) {
    if (context.notes === "none" || !isObject(property) || typeof property.description !== "string")
        return "";
    let text = property.description.replace(/\s+/g, " ").trim().replace(/\.$/, "");
    if (text === "")
        return "";
    if (context.notes === "short" && text.length > NOTE_CHARS)
        text = `${text.slice(0, NOTE_CHARS - 1).trimEnd()}…`;
    return ` /* ${comment(text)} */`;
}
/** Whether a rendered type is a union or intersection at its top level, outside brackets and string literals. */
function isCompound(type) {
    let depth = 0;
    for (let index = 0; index < type.length; index++) {
        const char = type[index];
        if (char === '"') {
            while (++index < type.length && type[index] !== '"')
                if (type[index] === "\\")
                    index++;
        }
        else if ("{([<".includes(char))
            depth++;
        else if ("})]>".includes(char))
            depth--;
        else if (depth === 0 && (char === "|" || char === "&"))
            return true;
    }
    return false;
}
function union(types) {
    const unique = [...new Set(types)];
    if (unique.includes("unknown"))
        return "unknown";
    return unique.length === 0 ? "never" : unique.join(" | ");
}

return { codemodeSection, discover, namedNamespaces, DISCOVERY_GLOBALS };
})();
const TEXT_OUTPUT_SCHEMA = { type: "string" };

function toCodemodeDeclaration(tool, guidelines = []) {
    const bullets = guidelines.flatMap((guideline) => (guideline.trim() ? [`- ${guideline.trim()}`] : []));
    return {
        name: tool.name,
        description: bullets.length > 0 ? `${tool.description.trim()}\n\n${bullets.join("\n")}` : tool.description,
        inputSchema: tool.parameters,
        outputSchema: tool.outputSchema ?? TEXT_OUTPUT_SCHEMA,
    };
}
/** Tools a script may call: every given tool except the codemode tool itself. */
function getCodemodeCallableTools(tools) {
    return tools.filter((tool) => tool.name !== CODEMODE_TOOL_NAME);
}
/**
 * The `codemode` prompt section: the namespaces of the tools scripts can call, one line each, and the names of the
 * other tools, with declarations within `budget` (estimated tokens). It lists the tools without `direct` exposure;
 * with mode `only` also the active `direct` tools, with their declarations whatever the budget, since requests leave
 * those out. Deferred tools are not named, but their namespaces are listed. Listed tools carry their prompt
 * guidelines, which the system prompt only has for declared tools. Listing by exposure, not by the active set, keeps
 * the section unchanged when `tool_search` loads a tool. Pending namespaces are listed too, as connecting while none
 * of their tools are listed.
 */
function createCodemodeSection(tools, pending, active, mode, budget) {
    const hidden = (tool) => mode === "only" && tool.exposure === "direct" && active.has(tool.name);
    const listed = tools.filter((tool) => tool.exposure === "codemode" || tool.exposure === "deferred" || hidden(tool));
    const namespaces = new Map(listed.flatMap((tool) => (tool.namespace ? [[tool.namespace.name, tool.namespace]] : [])));
    for (const { namespace } of pending) {
        namespaces.set(namespace.name, { ...(namespaces.get(namespace.name) ?? namespace), pending: true });
    }
    return codemodeSection({
        tools: listed
            .filter((tool) => tool.exposure !== "deferred")
            .map((tool) => ({
            ...toCodemodeDeclaration(tool, tool.promptGuidelines),
            namespace: tool.namespace?.name,
        })),
        namespaces: [...namespaces.values()],
    }, budget, new Set(listed.filter(hidden).map((tool) => tool.name)));
}
/**
 * A declared tool's description followed by how scripts call it and what the call resolves to, or undefined for a tool
 * that resolves to its text, which the codemode tool's description says is the default. The arguments are the tool's
 * declared parameters, so they are not repeated.
 */
function describeScriptCall(tool) {
    const output = describeToolOutput(tool.name, toCodemodeDeclaration(tool).outputSchema);
    if (output === undefined)
        return undefined;
    return `${tool.description.trim()}\n\nCodemode: \`tools.${toCodemodeIdentifier(tool.name)}(args)\` resolves to ${output}.`;
}
/**
 * How the codemode tool presents tools that are both declared and callable from scripts:
 * - `on`: the descriptions of those that do not resolve to their text say how scripts call them and what the call
 *   resolves to; the `codemode` section lists only tools without `direct` exposure.
 * - `only`: requests leave out the declarations of active `direct` tools; the `codemode` section lists them.
 */
function prepareCodemodeLoadout(loadout, options) {
    const mode = options.getMode?.() ?? SETTINGS_DEFAULTS.codemode.mode;
    const callable = new Set(getCodemodeCallableTools(loadout.callable).map((tool) => tool.name));
    const declared = loadout.declared.filter((tool) => callable.has(tool.name));
    if (mode === "only") {
        const listed = options.getListedTools?.();
        return {
            hiddenDeclarations: declared
                .filter((tool) => loadout.getExposure(tool.name) === "direct" && (listed?.has(tool.name) ?? true))
                .map((tool) => tool.name),
        };
    }
    return {
        descriptions: Object.fromEntries(declared.flatMap((tool) => {
            const description = describeScriptCall(tool);
            return description === undefined ? [] : [[tool.name, description]];
        })),
    };
}

const { declared, callable, registered, active, listed, pending, mode, budget } = JSON.parse(json);
function discoveryCatalog() {
  const namespaces = new Map();
  const tools = callable.map(tool => {
    const namespace = tool.namespace;
    if (namespace && !namespaces.has(namespace.name)) namespaces.set(namespace.name, namespace);
    return { ...toCodemodeDeclaration(tool, tool.promptGuidelines), namespace: namespace?.name };
  });
  for (const namespace of pending) {
    namespaces.set(namespace.name, { ...(namespaces.get(namespace.name) ?? namespace), pending: true });
  }
  return { tools, namespaces: [...namespaces.values()] };
}
let catalog;
const current = () => catalog ??= discoveryCatalog();
const discoverCurrent = (name, args) => JSON.stringify(discover(current(), name, JSON.parse(args)));
return {
  loadout() {
    return JSON.stringify(prepareCodemodeLoadout({
      declared, callable, getExposure: name => declared.find(tool => tool.name === name)?.exposure,
    }, { getMode: () => mode, getListedTools: () => listed == null ? undefined : new Set(listed) }));
  },
  section() {
    return JSON.stringify(createCodemodeSection(registered, pending.map(namespace => ({ namespace })),
      new Set(active), mode, budget ?? SETTINGS_DEFAULTS.codemode.inlineBudget) ?? null);
  },
  runtime() {
    return {
      tools: JSON.stringify(callable.map(tool => ({ name: tool.name, jsName: toCodemodeIdentifier(tool.name),
        description: renderToolSample(toCodemodeDeclaration(tool, tool.promptGuidelines)) }))),
      globals: JSON.stringify(DISCOVERY_GLOBALS.map(name => ({ name, spread: true }))),
      discover: discoverCurrent,
    };
  },
  discover: discoverCurrent,
  named(name, args) {
    return namedNamespaces(current(), name, JSON.parse(args)).filter(ns => ns.pending === true).map(ns => ns.name);
  },
};
})
