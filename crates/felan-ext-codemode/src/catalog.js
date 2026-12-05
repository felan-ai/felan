(function(segmentWords, compareNames, json) {
const SETTINGS_DEFAULTS = { codemode: { mode: "on", inlineBudget: 3000 } };
const CODEMODE_TOOL_NAME = "codemode";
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

const TEXT_OUTPUT_SCHEMA = { type: "string" };

const DESCRIPTION_INTRO = `Run JavaScript that calls other tools. The input is raw JavaScript (not JSON, no code fence), run as an async function body in a QuickJS sandbox: top-level \`await\` and \`return\` work. No Node, file system, network, or timers.
- \`await tools.<name>({ ...args })\` resolves to a string, or an object if the tool's declaration says so, and rejects with an Error on failure. A tool whose declaration returns an object resolves on failure too when it returned that object; check its fields. Calls still running when the script ends are cancelled.
- Optional first line: \`// @options: {"max_output_tokens": 10000, "timeout_ms": 60000}\``;
/** One line per global. The details live in {@link CODEMODE_DOCS_PATH}. */
function describeGlobals(models) {
    const lines = [
        "Globals:",
        "- `text(value)`, `image(dataUrlOrImageBlock)`, `console.log(...)`, and top-level `return` add output; `exit()` ends the script. With several text items, each starts with a `==> text N/M <==` line, and `console` lines follow the other output in one `<console_output>` block. `image()` also saves the image to a temp file and the result names its path.",
        "- `store(key, value)` and `load(key)` keep JSON values across codemode calls.",
        "- `ALL_TOOLS`, `await searchTools(query, { limit?, namespace? })`, `await describeTool(name)`, `await describeNamespace(name)`: find unlisted tools, such as MCP tools.",
    ];
    if (models) {
        lines.push(`- \`models\`: classifiers and image generation. Read ${CODEMODE_DOCS_PATH} first.`);
    }
    return lines.join("\n");
}
/** Default for {@link CodemodeDescriptionOptions.inlineBudget}, in estimated tokens. */
const DEFAULT_CODEMODE_INLINE_BUDGET = SETTINGS_DEFAULTS.codemode.inlineBudget;
/** Characters per token when estimating the cost of a tool section. */
const CHARS_PER_TOKEN = 4;
/**
 * What a script sees of a tool: its description followed by its prompt guidelines, which the system
 * prompt only has for declared tools. Tools without an output schema resolve to their text output.
 */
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
/** `### \`id\` (\`raw name\`)` followed by the tool's description and declaration. */
function renderToolSection(declaration) {
    const id = toCodemodeIdentifier(declaration.name);
    const heading = id === declaration.name ? `### \`${id}\`` : `### \`${id}\` (\`${declaration.name}\`)`;
    return `${heading}\n${renderToolSample(declaration).trim()}`;
}
/**
 * Pick the tool sections that fit the budget, like OpenCode's catalog: in each round every group
 * (tools without a namespace first, then namespaces by name) places its cheapest remaining tool; a
 * group whose next tool does not fit drops out while the others continue. Every namespace is
 * represented before any namespace is complete.
 */
function selectCatalog(groups, budget) {
    if (budget === undefined)
        return new Set(groups.flatMap((group) => group.entries.map((entry) => entry.name)));
    const queues = groups.map((group) => [...group.entries].sort((a, b) => a.cost - b.cost));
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
/**
 * Model-facing description: the helper list, guidance for finding tools that are not listed, the
 * `models` API, and one section per listed tool, grouped by namespace. Deferred tools are never
 * listed and do not affect the description at all, so it stays the same while tools are registered
 * late (for example by MCP servers that connect). Tool sections are limited to `inlineBudget`.
 */
function createCodemodeDescription(tools, options = {}) {
    const declarations = getCodemodeCallableTools(tools)
        .filter((tool) => !options.deferred?.has(tool.name))
        .map((tool) => toCodemodeDeclaration(tool, options.guidelines?.get(tool.name)));
    const groups = new Map([["", { namespace: undefined, entries: [] }]]);
    for (const declaration of declarations) {
        const namespace = options.namespaces?.get(declaration.name);
        const key = namespace ? `ns:${namespace.name}` : "";
        const group = groups.get(key) ?? { namespace, entries: [] };
        groups.set(key, group);
        const section = renderToolSection(declaration);
        group.entries.push({ name: declaration.name, section, cost: Math.ceil(section.length / CHARS_PER_TOKEN) });
    }
    const ordered = [...groups.values()].sort((a, b) => a.namespace === undefined ? -1 : b.namespace === undefined ? 1 : compareNames(a.namespace.name, b.namespace.name));
    const shown = selectCatalog(ordered, options.inlineBudget);
    const sections = [DESCRIPTION_INTRO, describeGlobals(options.models === true)];
    if (declarations.length === 0)
        return sections.join("\n\n");
    const toolSections = ["Nested tools:"];
    for (const { namespace, entries } of ordered) {
        const visible = entries.filter((entry) => shown.has(entry.name));
        if (namespace) {
            // Only tools that did not fit the budget are counted as not listed here.
            const listing = visible.length === entries.length
                ? ""
                : visible.length === 0
                    ? " (tools not listed)"
                    : " (some tools not listed)";
            const description = namespace.description?.trim();
            toolSections.push(`## ${namespace.name}${listing}${description ? `\n${description}` : ""}`);
        }
        for (const entry of visible)
            toolSections.push(entry.section);
    }
    sections.push(toolSections.join("\n\n"));
    return sections.join("\n\n");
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
/**
 * What a script call resolves to, in one line: `a string`, the field names of an object (see
 * {@link describeFields}), the field names of each object in a union, the rendered type when it
 * fits on one line, or a pointer to `describeTool()` for anything longer. The full type of a large
 * schema would otherwise be sent with every request (#11501).
 */
function describeOutput(name, schema) {
    const type = renderToolOutputType(schema);
    if (type === "string")
        return "a string";
    const fields = schema === undefined ? undefined : (describeFields(schema, schema, 1) ?? describeUnionFields(schema, schema));
    if (fields)
        return `\`${fields}\``;
    if (!type.includes("\n"))
        return `\`${type}\``;
    return `a value; \`await describeTool(${JSON.stringify(name)})\` shows its type`;
}
/**
 * The field names of each variant of an `anyOf`/`oneOf` whose variants are all objects, joined by
 * `|`.
 */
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
/**
 * A declared tool's description followed by how scripts call it and what the call resolves to. The
 * arguments are the tool's declared parameters, so they are not repeated.
 */
function describeScriptCall(tool) {
    return `${tool.description.trim()}\n\nCodemode: \`tools.${toCodemodeIdentifier(tool.name)}(args)\` resolves to ${describeOutput(tool.name, toCodemodeDeclaration(tool).outputSchema)}.`;
}
/**
 * How the codemode tool presents tools that are both declared and callable from scripts:
 * - `on`: their descriptions say how scripts call them, and the codemode description
 *   lists only the callable tools without `direct` exposure.
 * - `only`: the codemode description lists every callable tool, and requests leave out the
 *   declarations of active `direct` tools.
 *
 * Listed tools carry their prompt guidelines, which the system prompt only has for declared tools.
 *
 * Listing by exposure, not by the active set, keeps the codemode description unchanged when
 * `tool_search` loads a tool, so loads do not redeclare codemode.
 */
function prepareCodemodeLoadout(loadout, options) {
    const mode = options.getMode?.() ?? SETTINGS_DEFAULTS.codemode.mode;
    const isDirect = (tool) => loadout.getExposure(tool.name) === "direct";
    const callable = getCodemodeCallableTools(loadout.callable);
    const callableNames = new Set(callable.map((tool) => tool.name));
    const descriptions = {};
    if (mode === "on") {
        for (const tool of loadout.declared) {
            if (callableNames.has(tool.name))
                descriptions[tool.name] = describeScriptCall(tool);
        }
    }
    const listed = mode === "only" ? callable : callable.filter((tool) => !isDirect(tool));
    const namespaces = new Map(listed.flatMap((tool) => {
        const namespace = loadout.getNamespace(tool.name);
        return namespace ? [[tool.name, namespace]] : [];
    }));
    const guidelines = new Map(listed.map((tool) => [tool.name, loadout.getPromptGuidelines(tool.name)]));
    descriptions[CODEMODE_TOOL_NAME] = createCodemodeDescription(listed, {
        models: options.models === true,
        namespaces,
        guidelines,
        deferred: new Set(listed.filter((tool) => loadout.getExposure(tool.name) === "deferred").map((tool) => tool.name)),
        inlineBudget: options.getInlineBudget?.() ?? DEFAULT_CODEMODE_INLINE_BUDGET,
    });
    const declaredNames = new Set(loadout.declared.map((tool) => tool.name));
    return {
        descriptions,
        hiddenDeclarations: mode === "only"
            ? callable.filter((tool) => isDirect(tool) && declaredNames.has(tool.name)).map((tool) => tool.name)
            : [],
    };
}

const DEFAULT_TOOL_SEARCH_LIMIT = 8;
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
/**
 * Search text of a tool: the description and the schema descriptions and property names, and
 * separately the namespace name, description, and instructions. The ranker reads the name from `name`.
 */
function createToolSearchDocument(tool, namespace) {
    const parts = [tool.description];
    schemaText(tool.parameters, tool.parameters, parts, new Set([tool.parameters]));
    const namespaceText = namespace
        ? [namespace.name, namespace.description ?? "", namespace.instructions ?? ""].join(" ")
        : "";
    return { name: tool.name, text: parts.filter((part) => part.trim()).join(" "), namespaceText };
}
/** Lowercase with characters invalid in script identifiers as `_`, so `dev-radius` matches `dev_radius`. */
function normalizeName(name) {
    return name
        .trim()
        .toLowerCase()
        .replace(/[^a-z0-9_$]/g, "_");
}
/**
 * Whether the whole query is the tool's name: its full name or a suffix after a `__` separator, so
 * `thread_read` and `app__thread_read` both name `mcp__app__thread_read`.
 */
function isExactNameQuery(query, name) {
    const normalized = normalizeName(name);
    return normalized === query || normalized.endsWith(`__${query}`);
}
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
/**
 * A query term in the name counts this many times its IDF. The text part of a term is at most
 * `k1 + 1` (2.2) times its IDF and about 1 for a single mention, so a name match beats any number of
 * mentions in the description.
 */
const NAME_WEIGHT = 3;
/**
 * A query term in the namespace name, description, or instructions counts this many times its IDF. They
 * are shared by every tool of the server, so they help find the server but not the tool in it.
 */
const NAMESPACE_WEIGHT = 0.5;
/**
 * Okapi BM25 over the description, with the name and the namespace as separate fields:
 * - a tool that matches more of the query's terms, in any field, ranks above one that matches
 *   fewer, whatever their scores: for `screenshot window`, a tool whose description has both words
 *   beats `window`, whose name has one;
 * - a query term in the name scores more than any number of mentions in the description;
 * - a tool whose whole local name is in the query (`app` in `peekaboo app` for
 *   `mcp__peekaboo__app`) gets a bonus worth one more match of every query term, so among tools
 *   matching as many terms it mostly wins over tools that only mention the words;
 * - a query that is exactly a tool's name ranks that tool first, before coverage.
 *
 * The description alone is length-normalized, so a long name or long namespace instructions do
 * not lower a tool's score. Ties keep document order.
 */
class Bm25Ranker {
    k1;
    b;
    constructor(options = {}) {
        this.k1 = options.k1 ?? 1.2;
        this.b = options.b ?? 0.75;
    }
    rank(query, documents, limit) {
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
            const norm = this.k1 * (1 - this.b + (this.b * document.textLength) / averageLength);
            let score = 0;
            let covered = 0;
            for (const term of queryTerms) {
                const count = document.textCounts.get(term) ?? 0;
                const weight = (document.nameTerms.has(term) ? NAME_WEIGHT : 0) +
                    (document.namespaceTerms.has(term) ? NAMESPACE_WEIGHT : 0) +
                    (count * (this.k1 + 1)) / (count + norm);
                if (weight > 0)
                    covered++;
                score += (idf.get(term) ?? 0) * weight;
            }
            if (score === 0)
                continue;
            const local = document.localNameTerms;
            if (local.length > 0 && local.every((term) => queryTerms.has(term)))
                score += fullNameBonus;
            matches.push({ name: document.name, score, covered, exact: isExactNameQuery(exactQuery, document.name) });
        }
        return matches
            .sort((a, b) => Number(b.exact) - Number(a.exact) || b.covered - a.covered || b.score - a.score)
            .slice(0, limit)
            .map(({ name, score }) => ({ name, score }));
    }
}

function isNamespaceName(namespace, query) {
    const queryId = toCodemodeIdentifier(query);
    return [namespace.name, ...(namespace.aliases ?? [])].some((name) => name === query || toCodemodeIdentifier(name) === queryId);
}
/**
 * `searchTools()`, `describeTool()`, and `describeNamespace()`: ranked search and lookup over the
 * script's nested tools and their namespaces.
 */
function createDiscoveryGlobals(tools, samples, options) {
    const ranker = new Bm25Ranker();
    const entry = (name) => ({ name: toCodemodeIdentifier(name), description: samples.get(name) ?? "" });
    return [
        {
            name: "searchTools",
            spread: true,
            execute: (args) => {
                const [query, searchOptions] = args;
                if (typeof query !== "string")
                    throw new Error("searchTools() expects a query string");
                const limit = searchOptions?.limit ?? DEFAULT_TOOL_SEARCH_LIMIT;
                if (typeof limit !== "number" || !Number.isInteger(limit) || limit <= 0) {
                    throw new Error("searchTools() limit must be a positive integer");
                }
                const namespace = searchOptions?.namespace;
                if (namespace !== undefined && namespace !== null && typeof namespace !== "string") {
                    throw new Error("searchTools() namespace must be a string");
                }
                const documents = tools.flatMap((tool) => {
                    const toolNamespace = options.getToolNamespace?.(tool.name);
                    if (namespace && (!toolNamespace || !isNamespaceName(toolNamespace, namespace)))
                        return [];
                    return [createToolSearchDocument(tool, toolNamespace)];
                });
                return ranker.rank(query, documents, limit).map((match) => entry(match.name));
            },
        },
        {
            name: "describeTool",
            spread: true,
            execute: (args) => {
                const [name] = args;
                if (typeof name !== "string")
                    throw new Error("describeTool() expects a tool name");
                const tool = tools.find((candidate) => candidate.name === name || toCodemodeIdentifier(candidate.name) === name);
                return tool ? samples.get(tool.name) : undefined;
            },
        },
        {
            name: "describeNamespace",
            spread: true,
            execute: (args) => {
                const [name] = args;
                if (typeof name !== "string")
                    throw new Error("describeNamespace() expects a namespace name");
                let namespace;
                const names = [];
                for (const tool of tools) {
                    const toolNamespace = options.getToolNamespace?.(tool.name);
                    if (!toolNamespace || !isNamespaceName(toolNamespace, name))
                        continue;
                    namespace ??= toolNamespace;
                    names.push(toCodemodeIdentifier(tool.name));
                }
                if (!namespace)
                    return undefined;
                return {
                    name: namespace.name,
                    ...(namespace.description ? { description: namespace.description } : {}),
                    ...(namespace.instructions ? { instructions: namespace.instructions } : {}),
                    tools: names,
                };
            },
        },
    ];
}

const { declared, callable, metadata, mode, budget } = JSON.parse(json);
const namespaces = name => metadata[name]?.namespace;
const guidelines = name => metadata[name]?.guidelines ?? [];
return {
  loadout() {
    return JSON.stringify(prepareCodemodeLoadout({
      declared, callable, getNamespace: namespaces, getPromptGuidelines: guidelines,
      getExposure: name => metadata[name]?.exposure
    }, { getMode: () => mode, getInlineBudget: () => budget }));
  },
  runtime() {
    const samples = new Map(callable.map(tool => [tool.name, renderToolSample(toCodemodeDeclaration(tool, guidelines(tool.name)))]));
    const globals = createDiscoveryGlobals(callable, samples, { getToolNamespace: namespaces });
    return {
      tools: JSON.stringify(callable.map(({ name }) => ({ name, jsName: toCodemodeIdentifier(name), description: samples.get(name) }))),
      discover(name, args) {
        return JSON.stringify(globals.find(global => global.name === name).execute(JSON.parse(args)));
      }
    };
  }
};
})
