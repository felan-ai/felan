// Replay-order contract for toBridgeContext (issues #106 + terra review must-fix).
//
// The bridge's prompt-capture registry records ctx.getSystemPrompt(), which pi renders
// from the canonical section builder (preamble, tools, rules, docs, addendum,
// project_context, skills, model, cwd, then customs). The transcript replays section patches
// in Map order, where a deleted-then-re-added section (skills vanishes while `read` and
// `bash` are both disabled, then returns) or a mid-session first appearance (skills
// becomes loadable) lands at the tail instead of its canonical slot. A name pi does not
// rank, such as `mcp_servers`, sorts after `cwd`. A change to custom-section order alone
// leaves no replay patch, so the recorded section order can recover the exact key.
import { describe, it } from "vitest";
import assert from "node:assert/strict";

import { __test } from "../../src/bridge/index.ts";

const { promptCaptures, toBridgeContext } = __test;

function systemMessage(overrides) {
	return { role: "system", content: "", timestamp: 0, ...overrides };
}

function userMessage(text) {
	return { role: "user", content: [{ type: "text", text }], timestamp: 0 };
}

/** A transcript from pi: a content-only head carrying the initial tool set, then
 *  full-section and diff patches. `skills` is deleted then re-added, as when `read` and
 *  `bash` are disabled for a turn and later re-enabled. */
const SKILLS_REORDERED = [
	systemMessage({ content: "", toolsAdded: [{ name: "read", description: "", parameters: {} }] }),
	systemMessage({
		sections: { preamble: "P", tools: "T", rules: "R", docs: "D", cwd: "/w" },
	}),
	systemMessage({ sections: { skills: null } }),
	systemMessage({ sections: { skills: "S", cwd: "/w" } }),
	userMessage("go"),
];

/** A section pi does not rank today (say a future `environment`) present from the first
 *  patch, where the replay would put it before `cwd`. */
const UNKNOWN_SECTION_CANONICAL = [
	systemMessage({ content: "", toolsAdded: [{ name: "read", description: "", parameters: {} }] }),
	systemMessage({
		sections: { preamble: "P", tools: "T", rules: "R", docs: "D", environment: "E", cwd: "/w" },
	}),
	userMessage("go"),
];

/** The issue #153 shape: the built-ins (including `cwd`) are in the replay Map from the
 *  first patch, and a later patch introduces `mcp_servers` — the section pi's MCP extension
 *  adds once its servers connect — alongside an `addendum` that the first render did not
 *  have. Ranking unlisted names after the built-ins is what keeps `mcp_servers` from
 *  inheriting `addendum`'s rank and jumping ahead of `cwd`. */
const MCP_SECTION_LATE = [
	systemMessage({ content: "", toolsAdded: [{ name: "read", description: "", parameters: {} }] }),
	systemMessage({
		sections: {
			preamble: "P", tools: "T", rules: "R", docs: "D",
			project_context: "C", skills: "S", cwd: "/w",
		},
	}),
	systemMessage({ sections: { addendum: "A", mcp_servers: "M" } }),
	userMessage("go"),
];

function replayedSystemPrompt(messages) {
	const context = toBridgeContext({ messages, tools: undefined, systemPrompt: undefined });
	return context.systemPrompt;
}

describe("toBridgeContext section replay order", () => {
	it("re-emits sections in canonical order after a delete-then-re-add reorders the Map", () => {
		// Map replay order after the skills re-add: preamble, tools, rules, docs, cwd, skills.
		// Canonical order puts skills before cwd. Byte-equality with the canonical render is
		// what lets the prompt-capture exact-key lookup match.
		assert.equal(replayedSystemPrompt(SKILLS_REORDERED), ["P", "T", "R", "D", "S", "/w"].join("\n\n"));
	});

	it("ranks a section pi does not know about after cwd", () => {
		assert.equal(replayedSystemPrompt(UNKNOWN_SECTION_CANONICAL), ["P", "T", "R", "D", "/w", "E"].join("\n\n"));
	});

	it("puts a late-introduced custom section after cwd, matching pi's builder order", () => {
		// pi's buildSystemPrompt renders: preamble, tools, rules, docs, addendum,
		// project_context, skills, model, cwd, then every custom section.
		assert.equal(
			replayedSystemPrompt(MCP_SECTION_LATE),
			["P", "T", "R", "D", "A", "C", "S", "/w", "M"].join("\n\n"),
		);
	});

	// Felan: pi names the request's model in a built-in `model` section between skills and cwd.
	it("keeps the model section before cwd when a later patch introduces it", () => {
		const messages = [
			systemMessage({ sections: { preamble: "P", skills: "S", cwd: "/w", myextension: "X" } }),
			systemMessage({ sections: { model: "N" } }),
			userMessage("go"),
		];
		assert.equal(replayedSystemPrompt(messages), ["P", "S", "N", "/w", "X"].join("\n\n"));
	});

	it("keeps a custom section appended after the built-ins", () => {
		const messages = [
			systemMessage({ content: "", toolsAdded: [{ name: "read", description: "", parameters: {} }] }),
			systemMessage({ sections: { preamble: "P", tools: "T", cwd: "/w", myextension: "X" } }),
			userMessage("go"),
		];
		assert.equal(replayedSystemPrompt(messages), ["P", "T", "/w", "X"].join("\n\n"));
	});

	it("uses a recorded custom order to recover the exact capture key", () => {
		const content = "Base instructions.";
		const preamble = "Preamble";
		const cwd = "/transposed";
		const mcp = "<mcp_servers>Connected servers</mcp_servers>";
		const style = "<output_style>Keep replies short.</output_style>";
		const recorded = [content, preamble, cwd, mcp, style].join("\n\n");
		promptCaptures.record(recorded, {
			contextFiles: [], skills: [], sections: { mcp_servers: "Connected servers", output_style: "Keep replies short." },
		}, "turn_start");
		const messages = [
			systemMessage({ content, sections: { cwd, preamble, output_style: style, mcp_servers: mcp } }),
			userMessage("go"),
		];

		const systemPrompt = replayedSystemPrompt(messages);
		assert.equal(systemPrompt, recorded);
		assert.equal(promptCaptures.resolveOrDerive(systemPrompt).source, "turn_start");
	});

	it("leaves a changed custom section unmatched even when its length is unchanged", () => {
		const cwd = "/unmatched";
		const mcp = "<mcp_servers>Available servers</mcp_servers>";
		const style = "<output_style>Use terse replies.</output_style>";
		const recorded = [cwd, mcp, style].join("\n\n");
		promptCaptures.record(recorded, {
			contextFiles: [], skills: [], sections: { mcp_servers: "Available servers", output_style: "Use terse replies." },
		}, "turn_start");
		const changedStyle = style.replace("terse", "plain");
		const messages = [
			systemMessage({ sections: { cwd, output_style: changedStyle, mcp_servers: mcp } }),
			userMessage("go"),
		];

		const systemPrompt = replayedSystemPrompt(messages);
		assert.equal(systemPrompt, [cwd, changedStyle, mcp].join("\n\n"));
		assert.throws(() => promptCaptures.resolveOrDerive(systemPrompt), /no capture for this .* system prompt/);
	});

	it("renders the canonical head alone unchanged (fresh-session shape)", () => {
		const messages = [
			systemMessage({
				sections: { preamble: "P", tools: "T", rules: "R", docs: "D", skills: "S", cwd: "/w" },
			}),
			userMessage("go"),
		];
		assert.equal(replayedSystemPrompt(messages), ["P", "T", "R", "D", "S", "/w"].join("\n\n"));
	});

	it("joins text-array content like string content", () => {
		const messages = [
			systemMessage({ content: [{ type: "text", text: "A" }, { type: "text", text: "B" }] }),
			systemMessage({ sections: { cwd: "/w" } }),
			userMessage("go"),
		];
		assert.equal(replayedSystemPrompt(messages), ["A\nB", "/w"].join("\n\n"));
	});

	it("reconstructs the tool set through removals and re-adds", () => {
		const grepTool = { name: "grep", description: "", parameters: {} };
		const readTool = { name: "read", description: "", parameters: {} };
		const context = toBridgeContext({
			messages: [
				systemMessage({ toolsAdded: [readTool, grepTool] }),
				systemMessage({ toolsRemoved: [{ name: "read" }] }),
				systemMessage({ toolsAdded: [readTool] }),
				userMessage("go"),
			],
			tools: undefined,
			systemPrompt: undefined,
		});
		assert.deepEqual(context.tools, [grepTool, readTool]);
	});

	it("returns a context without system messages unchanged (systemless call shape)", () => {
		const context = { messages: [userMessage("go")], systemPrompt: "P", tools: [] };
		const original = structuredClone(context);
		assert.deepEqual(toBridgeContext(context), original);
	});
});
