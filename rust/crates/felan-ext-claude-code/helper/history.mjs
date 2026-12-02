import { mkdirSync, readFileSync, realpathSync, renameSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { join } from 'node:path';
import { randomUUID } from 'node:crypto';
var MAX_SANITIZED_LENGTH = 200;
function getClaudeDir(claudeDir) {
  return claudeDir ?? process.env.CLAUDE_CONFIG_DIR ?? join(homedir(), ".claude");
}
function normalizeProjectPath(projectPath) {
  try {
    return realpathSync(projectPath).normalize("NFC");
  } catch {
    return projectPath.normalize("NFC");
  }
}
function projectPathToHash(projectPath) {
  const sanitized = projectPath.replace(/[^a-zA-Z0-9]/g, "-");
  if (sanitized.length <= MAX_SANITIZED_LENGTH) return sanitized;
  let h = 0;
  for (let i = 0; i < projectPath.length; i++)
    h = (h << 5) - h + projectPath.charCodeAt(i) | 0;
  return `${sanitized.slice(0, MAX_SANITIZED_LENGTH)}-${Math.abs(h).toString(36)}`;
}
function getProjectDir(projectPath, claudeDir) {
  return join(getClaudeDir(claudeDir), "projects", projectPathToHash(normalizeProjectPath(projectPath)));
}
function getSessionPath(sessionId, projectPath, claudeDir) {
  return join(getProjectDir(projectPath, claudeDir), `${sessionId}.jsonl`);
}

function repairToolPairing(messages) {
  const result = [];
  let pending = null;
  const synthetic = (id) => ({
    type: "tool_result",
    tool_use_id: id,
    content: "[no tool result recorded]",
    is_error: true
  });
  const flushPending = () => {
    if (pending && pending.size > 0) {
      result.push({ role: "user", content: [...pending].map(synthetic) });
    }
    pending = null;
  };
  for (const msg of messages) {
    if (msg.role === "assistant") {
      flushPending();
      const ids = /* @__PURE__ */ new Set();
      if (Array.isArray(msg.content)) {
        for (const b of msg.content) {
          if (b.type === "tool_use" && typeof b.id === "string") ids.add(b.id);
        }
      }
      result.push(msg);
      pending = ids.size > 0 ? ids : null;
      continue;
    }
    const blocks = Array.isArray(msg.content) ? msg.content : null;
    const hasToolResults = blocks?.some((b) => b.type === "tool_result") ?? false;
    if (!pending && !hasToolResults) {
      result.push(msg);
      continue;
    }
    const input = blocks ?? (typeof msg.content === "string" && msg.content ? [{ type: "text", text: msg.content }] : []);
    const provided = /* @__PURE__ */ new Set();
    const kept = input.filter((b) => {
      if (b.type !== "tool_result") return true;
      if (pending?.has(b.tool_use_id)) {
        provided.add(b.tool_use_id);
        return true;
      }
      return false;
    });
    if (pending) {
      const missing = [...pending].filter((id) => !provided.has(id)).map(synthetic);
      kept.unshift(...missing);
      pending = null;
    }
    if (kept.length === 0) {
      if (result.length === 0) {
        result.push({ role: "user", content: [{ type: "text", text: "[orphaned tool result removed]" }] });
      }
      continue;
    }
    result.push({ ...msg, content: kept });
  }
  flushPending();
  return result;
}

// src/session.ts
var ADJECTIVES = [
  "ancient",
  "bold",
  "bright",
  "calm",
  "clever",
  "cool",
  "crimson",
  "daring",
  "eager",
  "fast",
  "fierce",
  "gentle",
  "golden",
  "happy",
  "hidden",
  "iron",
  "keen",
  "lively",
  "mighty",
  "nimble",
  "pale",
  "proud",
  "quick",
  "rapid",
  "sharp",
  "silent",
  "smooth",
  "steady",
  "swift",
  "vivid",
  "warm",
  "wild"
];
var NOUNS = [
  "arrow",
  "badge",
  "beacon",
  "blade",
  "brook",
  "castle",
  "cedar",
  "cloud",
  "comet",
  "crest",
  "dawn",
  "drift",
  "eagle",
  "ember",
  "falcon",
  "flame",
  "forge",
  "gale",
  "grove",
  "harbor",
  "hawk",
  "jade",
  "kettle",
  "lance",
  "maple",
  "marsh",
  "needle",
  "oak",
  "pearl",
  "pine",
  "ridge",
  "river",
  "rune",
  "sage",
  "shade",
  "spark",
  "stone",
  "thorn",
  "tower",
  "wave"
];
function pick(arr) {
  return arr[Math.floor(Math.random() * arr.length)];
}
function generateSlug() {
  return `${pick(ADJECTIVES)}-${pick(ADJECTIVES)}-${pick(NOUNS)}`;
}
function syntheticMessageId() {
  return `msg_syn_${randomUUID().replace(/-/g, "").slice(0, 24)}`;
}
function syntheticRequestId() {
  return `req_syn_${randomUUID().replace(/-/g, "").slice(0, 24)}`;
}

function promptText(content) {
  if (typeof content === 'string') return content;
  if (!Array.isArray(content) || content.some(b => b?.type === 'tool_result')) return '';
  const parts = [];
  let hasText = false;
  for (const block of content) {
    if (block.type === 'text' && block.text) {
      hasText = true;
      parts.push(block.text);
    } else if (block.type !== 'text' && block.type !== 'image') {
      parts.push(`[${block.type}]`);
    }
  }
  return hasText ? parts.join('\n') : '';
}
function validId(id) { return typeof id === 'string' && id.length === 36 && /^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/i.test(id); }
function previousAttachments(cwd, id) {
  if (!validId(id)) return [];
  const parents = new Map(), attachments=[];
  let ordinal=0;
  try {
    for (const line of readFileSync(getSessionPath(id,cwd), 'utf8').split('\n')) {
      if (!line.trim()) continue;
      const r=JSON.parse(line);
      if(r.type==='user') { const text=promptText(r.message?.content); if(text) parents.set(r.uuid,{ordinal:ordinal++,text}); }
      if(r.type==='attachment' && r.parentUuid !== null && parents.has(r.parentUuid)) {
        const parent=parents.get(r.parentUuid); parents.set(r.uuid,parent);
        if(r.attachment?.type==='file') attachments.push({...parent,attachment:r.attachment});
      }
    }
  } catch {
    // A killed SDK process can leave a partial line. Rebuild without attachments.
    return [];
  }
  return attachments;
}
function verifyWrittenSession(path, expectedSessionId, expectedRecordCount) {
  let stat, content;
  try { stat = statSync(path); }
  catch (error) { return [`file missing after save — path=${path} err=${error.message}`]; }
  try { content = readFileSync(path, 'utf8'); }
  catch (error) { return [`file unreadable — path=${path} size=${stat.size} err=${error.message}`]; }
  const lines = content.split('\n').filter(line => line.trim());
  if (lines.length !== expectedRecordCount) {
    return [`record count mismatch — expected=${expectedRecordCount} actual=${lines.length} path=${path} bytes=${content.length}`];
  }
  try {
    const first = JSON.parse(lines[0]).sessionId;
    const last = JSON.parse(lines.at(-1)).sessionId;
    if (first !== expectedSessionId || last !== expectedSessionId) {
      return [`sessionId drift — expected=${expectedSessionId} first=${first} last=${last}`];
    }
  } catch (error) { return [`malformed JSONL — path=${path} err=${error.message}`]; }
  return [];
}
function rebuild(cwd, model, history, previous, rotate, onWarning) {
  cwd=normalizeProjectPath(cwd);
  const carried=previousAttachments(cwd,previous), records=[], sessionId=validId(previous) && !rotate ? previous : randomUUID(), slug=generateSlug();
  let parentUuid=null, timestamp=Date.now(), ordinal=0;
  const add=(type,data)=>{
    const uuid=randomUUID();
    const base={uuid,parentUuid,sessionId,timestamp:new Date(timestamp++).toISOString(),isSidechain:false,cwd,userType:'external',version:'2.1.83',gitBranch:'HEAD',slug,entrypoint:'cli'};
    records.push(type==='attachment' ? {type,...data,...base} : {type,...base,...data});
    parentUuid=uuid;
  };
  for(const {role,content} of repairToolPairing(history)) {
    if(role==='assistant') {
      const blocks=typeof content==='string' ? [{type:'text',text:content}] : content;
      add(role,{requestId:syntheticRequestId(),message:{id:syntheticMessageId(),type:'message',role,model:model ?? 'claude-sonnet-4-6',content:blocks,stop_reason:blocks.some(b=>b.type==='tool_use')?'tool_use':'end_turn',stop_sequence:null,usage:{input_tokens:0,output_tokens:0}}});
    } else {
      if(Array.isArray(content)) {
        const results=content.filter(b=>b.type==='tool_result').map(b=>({type:b.type,tool_use_id:b.tool_use_id,content:b.content,...(b.is_error?{is_error:true}:{})}));
        const rest=content.filter(b=>b.type!=='tool_result');
        if(results.length) add(role,{message:{role,content:results}});
        if(rest.length) add(role,{message:{role,content:rest}});
      } else add(role,{message:{role,content}});
      const text=promptText(content);
      if(text) {
        for(const a of carried) if(a.ordinal===ordinal && a.text===text) add('attachment',{attachment:a.attachment});
        ordinal++;
      }
    }
  }
  if(!records.length) return undefined;
  mkdirSync(getProjectDir(cwd),{recursive:true});
  const target=getSessionPath(sessionId,cwd);
  const data=records.map(r=>JSON.stringify(r)+'\n').join('');
  if (sessionId===previous) {
    const staging=target+'.'+randomUUID()+'.tmp';
    writeFileSync(staging,data,{flag:'wx',mode:0o600});
    try { renameSync(staging,target); } finally { rmSync(staging,{force:true}); }
    rmSync(join(getProjectDir(cwd),sessionId),{force:true,recursive:true});
  } else writeFileSync(target,data,{flag:'wx',mode:0o600});
  if (onWarning) {
    for (const warning of verifyWrittenSession(target, sessionId, records.length)) onWarning(warning, target);
  }
  return sessionId;
}

export { getSessionPath, rebuild, repairToolPairing, verifyWrittenSession };
