import { ChildProcess } from "node:child_process";
import { readFileSync } from "node:fs";
import { chmod, lstat, rm, symlink, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { HostAgentRuntime } from "../../../original/packages/agent-core/dist/host-agent-runtime.js";
import {
  createLogger,
  createSilentLogger,
  isLoggerLevel,
  isLogLevel,
  LOG_LEVELS,
} from "../../../original/packages/agent-core/dist/logger.js";

const [root, settings, steps] = JSON.parse(readFileSync(0, "utf8"));
const cwd = join(root, "workspace");
const host = { name: "Felan", version: "1.2.3" };
const classifier = { classify: async () => ({ answers: {} }) };
const runtime = new HostAgentRuntime(cwd, {
  sessionStorageRoot: join(root, "session"),
  agentStorageRoot: join(root, "agent"),
  host,
  ...settings,
  ...(settings.classifier && { classifier }),
});
host.version = "changed";
let before;
async function logs() {
  const records = [];
  const logger = createLogger({
    bindings: { component: "core" },
    now: () => new Date(0),
    destination: {
      write(record) {
        records.push(record);
        throw Error("sink failed");
      },
    },
  });
  createSilentLogger().error("nope");
  logger.debug("hidden");
  logger.info({ count: 2 }, "kept");
  logger.child({ request: "prune" }).warn("child");
  logger.error({ ok: true, skip: undefined, err: new Error("boom") });
  let called = false;
  createLogger({
    destination: {
      write: async () => {
        called = true;
        throw Error("async sink failed");
      },
    },
  }).warn("still ok");
  await Promise.resolve();
  return [
    called,
    LOG_LEVELS,
    isLogLevel("debug"),
    isLoggerLevel("off"),
    isLoggerLevel("trace"),
    records,
  ];
}
async function processCase(kind, command, options) {
  const opts = { shellFlavor: "posix", login: false, ...options };
  const handle = kind === "pty"
    ? await runtime.terminals.startShell(command, opts)
    : kind === "pipe"
    ? await runtime.processes.startShell(command, opts)
    : await runtime.processes.startStdio(command, opts.args ?? [], opts);
  const until = async (test) => {
    let offset = 0;
    let output = "";
    const deadline = Date.now() + 15000;
    while (Date.now() < deadline) {
      const s = await handle.read(offset, { waitMs: 500 });
      offset = s.nextOffset;
      output += Buffer.from(s.output).toString();
      if (test(s, output)) return;
      if (!s.running) throw Error("exited before marker");
    }
    throw Error("timed out waiting for child");
  };
  let cleanupGroup = Boolean(opts.killGroup);
  const snap = (s) => ({ ...s, output: Buffer.from(s.output).toString() });
  try {
    if (opts.ready) await until((_, out) => out.includes(opts.ready));
    if (opts.input !== undefined) await handle.write(Buffer.from(opts.input));
    if (opts.interrupt) await handle.interrupt();
    if (opts.terminate) {
      await handle.terminate(opts.terminate);
      cleanupGroup = false;
    }
    if (opts.closeInput) await handle.closeInput();
    await until((s) => !s.running);
    const result = [
      snap(
        await handle.read(opts.afterOffset ?? 0, { maxBytes: opts.maxBytes }),
      ),
    ];
    if (kind === "stdio") {
      for (const method of ["readStdout", "readStderr"]) {
        result.push(snap(await handle[method](0, { maxBytes: opts.maxBytes })));
      }
    }
    if (opts.afterExit) {
      if (opts.disposeBefore) await handle.dispose();
      await writeFile(join(cwd, opts.afterExit + ".go"), "");
      let done = false;
      for (let i = 0; i < 1000 && !done; i++) {
        try {
          done = readFileSync(join(cwd, opts.afterExit + ".done"), "utf8") ===
            "done";
        } catch {}
        if (!done) await delay(10);
      }
      if (!done) throw Error("timed out waiting for late descendant");
      cleanupGroup = false;
      result.push(
        done,
        snap(await handle.read(opts.disposeBefore ? 0 : result[0].nextOffset)),
      );
    }
    await handle.dispose();
    await handle.dispose();
    result.push(snap(await handle.read(0)));
    return result;
  } finally {
    if (cleanupGroup && handle.pid) {
      try {
        process.kill(-handle.pid, "SIGKILL");
      } catch (e) {
        if (e.code !== "ESRCH") throw e;
      }
    }
    await handle.dispose();
  }
}
async function run([action, path = "", opt = {}]) {
  const store = opt.scope ? runtime.storage(opt.scope) : runtime;
  const options = { ...opt };
  if (opt.aborted) options.signal = AbortSignal.abort();
  switch (action) {
    case "meta":
      return [
        runtime.kind,
        runtime.cwd,
        runtime.host,
        runtime.userHome !== undefined,
        runtime.classifier === classifier,
        runtime.logger.level,
        runtime.storage() === runtime.storage("session"),
      ];
    case "env":
      return runtime.getEnvironmentVariable(path) ?? null;
    case "log":
      return logs();
    case "link":
      await symlink(opt.target, join(cwd, path));
      break;
    case "read":
      return [...await store.readFile(path, options)];
    case "readAgent":
      return [...await runtime.readAgentFile(path)];
    case "write":
      await store.writeFile(path, Uint8Array.from(opt.bytes ?? []), options);
      break;
    case "append":
      await store.appendFile(path, Uint8Array.from(opt.bytes));
      break;
    case "mkdir":
      await store.mkdir(path, options);
      break;
    case "remove":
      await store.remove(path, options);
      break;
    case "list":
      return store.listFiles(path, options);
    case "inspect": {
      const info = await runtime.files.inspect(path);
      before = info;
      return info.kind;
    }
    case "info":
      return runtime.files.inspect(path);
    case "snapshot": {
      const { info, content, truncated } = await runtime.files.snapshot(
        path,
        opt.maxBytes,
      );
      return [
        info.kind,
        before?.identity === info.identity,
        [...content],
        truncated,
      ];
    }
    case "move":
      await runtime.files.move(path, opt.target);
      break;
    case "privateDir":
      await runtime.files.ensurePrivateDirectory(path, options);
      break;
    case "rmdir":
      await runtime.files.removeEmptyDirectory(path);
      break;
    case "conditional":
      await runtime.files.append(
        path,
        Uint8Array.from(opt.bytes),
        opt.expected ? before : undefined,
      );
      break;
    case "private": {
      const dir = await runtime.privateRuntime.ensureDirectory(path);
      try {
        const mode = (await lstat(dir)).mode & 0o7777;
        await chmod(dir, 0o755);
        try {
          await runtime.privateRuntime.ensureDirectory(path);
          return [mode];
        } catch (e) {
          return [mode, e.message];
        }
      } finally {
        await rm(dir, { recursive: true });
      }
    }
    case "piShell": {
      const { getShellConfig } = await import(
        "../../../original/packages/agent-core/node_modules/@earendil-works/pi-coding-agent/dist/utils/shell.js"
      );
      const { shell, args } = getShellConfig(path || undefined);
      return [shell, args];
    }
    case "touch":
      await runtime.files.touch(path, opt.time);
      return (await runtime.files.inspect(path)).modifiedAt;
    case "canonical":
      return runtime.files.canonicalPath(path);
    case "signalFallback": {
      const original = process.kill.bind(process), destinations = [];
      const originalChildKill = ChildProcess.prototype.kill;
      ChildProcess.prototype.kill = function (signal) {
        if (signal === "SIGTERM") destinations.push(Math.sign(this.pid));
        return originalChildKill.call(this, signal);
      };
      process.kill = (pid, signal) => {
        if (signal === "SIGTERM") destinations.push(Math.sign(pid));
        if (pid < 0) {
          throw Object.assign(Error("Operation not permitted"), {
            code: "EPERM",
          });
        }
        return original(pid, signal);
      };
      try {
        await runtime.exec(
          process.execPath,
          ["-e", "setTimeout(()=>{},30000)"],
          { timeout: 20 },
        );
        return destinations;
      } finally {
        process.kill = original;
        ChildProcess.prototype.kill = originalChildKill;
      }
    }
    case "combined": {
      const result = await runtime.exec("node", [
        "-e",
        "process.stdout.write('x'.repeat(768)); process.stderr.write('y'.repeat(768))",
      ], { maxBuffer: 1024 });
      return [
        result.killed,
        result.code !== 0,
        result.truncated,
        result.stdout.length + result.stderr.length,
        /^x*$/.test(result.stdout),
        /^y*$/.test(result.stderr),
      ];
    }
    case "inheritedOverflow": {
      let result;
      try {
        result = await runtime.exec("node", ["-e", opt.script], {
          maxBuffer: 1024,
          timeout: 3000,
        });
        return result;
      } finally {
        const pid = Number(readFileSync(join(cwd, "detached.pid"), "utf8"));
        try {
          process.kill(pid, "SIGKILL");
        } catch (e) {
          if (e.code !== "ESRCH") throw e;
        }
      }
    }
    case "shell":
      return runtime.shell(path, options);
    case "exec":
      return runtime.exec(path, opt.args ?? [], options);
    case "pipe":
    case "pty":
    case "stdio":
      return processCase(action, path, options);
    case "cancel": {
      const ctl = new AbortController();
      const file = join(cwd, "child.pid");
      const command = runtime.shell("sleep 30 & echo $! > child.pid; wait", {
        signal: ctl.signal,
      });
      let pid;
      try {
        for (let i = 0; i < 1000 && !pid; i++) {
          try {
            pid = Number(readFileSync(file, "utf8").trim());
          } catch {}
          if (!pid) await delay(10);
        }
        if (!pid) throw Error("missing child pid");
        ctl.abort();
        const result = await command;
        for (let i = 0; i < 1000; i++) {
          try {
            process.kill(pid, 0);
          } catch (e) {
            if (e.code === "ESRCH") return [result, true];
            throw e;
          }
          await delay(10);
        }
        return [result, false];
      } finally {
        ctl.abort();
        await command;
        if (pid) {
          try {
            process.kill(pid, "SIGKILL");
          } catch (e) {
            if (e.code !== "ESRCH") throw e;
          }
        }
      }
    }
    case "writeFixture":
      await writeFile(join(cwd, path), Buffer.from(opt.bytes));
      break;
    default:
      throw Error(`Unknown reference operation ${action}`);
  }
  return null;
}
const results = [];
for (const step of steps) {
  try {
    results.push(await run(step));
  } catch (e) {
    if (
      e.message.startsWith("timed out waiting for") ||
      e.message === "exited before marker"
    ) throw e;
    results.push({ error: e.message, code: e.code ?? null });
  }
}
console.log(JSON.stringify(results));
