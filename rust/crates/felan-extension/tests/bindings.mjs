export async function bindings(root, pi) {
  const {
    configField,
    defineExtensionConfig,
    resolveExtensionConfigs,
    getExtensionConfigCliOptions,
    parseExtensionConfigCliValue,
    associateExtensionConfig,
  } = await import(new URL("dist/extension-config.js", root));
  const {
    defineServiceContract,
    createFelanServiceRegistry,
    createExtensionServiceAccess,
  } = await import(new URL("dist/services.js", root));
  const { bindFelanExtension } = await import(
    new URL("dist/extensions.js", root)
  );
  const { collectCapabilities, formatCapabilitiesSection } = await import(
    new URL("dist/capabilities.js", root)
  );
  const { createExtensionRuntime, loadExtensionFromFactory } = await import(
    new URL("extensions/loader.js", pi)
  );
  const { ExtensionRunner } = await import(new URL("extensions/runner.js", pi));
  const { createEventBus } = await import(new URL("event-bus.js", pi));
  const { wrapRegisteredTool } = await import(
    new URL("extensions/wrapper.js", pi)
  );
  const error = async (fn) => {
    try {
      await fn();
      return null;
    } catch (e) {
      return e.message;
    }
  };
  const def = defineExtensionConfig({
    id: "demo",
    title: "Probe",
    fields: {
      maxItems: configField.number({ default: 2, description: "Items" }),
      secret: configField.string({
        default: "",
        description: "Private",
        sensitive: true,
      }),
      style: configField.optionalEnum(["a", "b"], { description: "Style" }),
      json: configField.json({
        default: { a: 1 },
        description: "JSON",
        cliName: false,
      }),
    },
  });
  const key = defineServiceContract("example.probe", 1),
    other = defineServiceContract("example.missing", 2);
  const services = createFelanServiceRegistry();
  services.set(key, "parent");
  const child = services.fork();
  const access = createExtensionServiceAccess(child, { required: [key] });
  const parent = access.get(key);
  child.set(key, "child");
  const svc = [
    parent,
    access.get(key),
    await error(() => child.set(key, "duplicate")),
    await error(() => access.get(other)),
    await error(() =>
      createExtensionServiceAccess(child, { optional: [key], required: [key] })
    ),
    await error(() =>
      createExtensionServiceAccess(child, { required: [other] }).get(other)
    ),
  ];
  child.revoke();
  svc.push(await error(() => access.get(key)), services.get(key));
  const config = resolveExtensionConfigs([def], [{
    extensionId: "demo",
    values: { maxItems: 3 },
    source: "a",
  }, { extensionId: "demo", values: { maxItems: 9 }, source: "b" }]).get(
    "demo",
  );
  const cli = getExtensionConfigCliOptions([def]);
  const configResults = [
    config,
    cli.map((x) => x.name),
    ["0x10", "0x10000000000000000000000000000000000003", "0x20000000000003"]
      .map((v) => parseExtensionConfigCliValue(cli[0], v)),
    await error(() => parseExtensionConfigCliValue(cli[1], "c")),
  ];
  let api;
  const calls = [],
    writes = [],
    bounds = [],
    extensions = [],
    runtime = createExtensionRuntime();
  for (const name of ["first", "second"]) {
    const ext = async (pi) => {
      if (name === "first") api = pi;
      pi.registerCapability({ id: name, instructions: ` ${name} text ` });
      const tool = (label) => ({
        name: "common",
        label,
        description: "probe",
        parameters: { type: "object" },
        async execute(id, args, sig, update, ctx) {
          update({ content: [] });
          calls.push([
            id,
            args,
            sig.aborted,
            ctx.sessionManager.getSessionId(),
          ]);
          return { content: [], details: null };
        },
      });
      pi.registerTool(tool(name));
      pi.registerCommand("demo", { handler: async () => {} });
      pi.on("session_start", () => {
        pi.registerTool(tool(name + " late"));
        pi.registerShortcut(name === "first" ? "CTRL+Y" : "ctrl+y", {
          handler: async () => {},
        });
      });
    };
    associateExtensionConfig(ext, def);
    const bound = bindFelanExtension(
      name,
      ext,
      { cwd: "/probe" },
      "/agent",
      config,
      undefined,
      services,
      {},
      undefined,
      async (name, patch) => {
        writes.push([name, patch]);
      },
    );
    bounds.push(bound);
    extensions.push(
      await loadExtensionFromFactory(
        bound.factory,
        "/probe",
        createEventBus(),
        runtime,
        name,
      ),
    );
  }
  const runner = new ExtensionRunner(extensions, runtime, "/probe", {
    getSessionId: () => "session",
  }, {});
  const tools = () =>
    runner.getAllRegisteredTools().map(
      (x) => [x.definition.name, x.definition.label],
    );
  const early = tools();
  await runner.emit({ type: "session_start", reason: "startup" });
  const late = tools();
  const wrapped = wrapRegisteredTool(runner.getAllRegisteredTools()[0], runner);
  const result = await wrapped.execute(
    "call",
    { n: 2 },
    new AbortController().signal,
    (r) => calls.push(r),
  );
  const shortcuts = Array.from(
    runner.getShortcuts({}),
    ([k, v]) => [k, v.extensionPath],
  );
  const warnings = runner.getShortcutDiagnostics().map(
    (s) => [s.path, s.message],
  );
  const commands = runner.getRegisteredCommands().map((c) => c.invocationName);
  const capabilities = formatCapabilitiesSection(collectCapabilities(bounds));
  const uiForm = {
    title: "Probe",
    fallback: "Probe",
    input: { fields: [] },
    actions: [],
  };
  const ui = [
    api.ui.canRequest(uiForm),
    await api.ui.request(uiForm),
    await api.ui.request(uiForm, { signal: AbortSignal.abort() }),
    await error(() => api.ui.removeStatus("id")),
  ];
  await api.updateConfig({ maxItems: 6 });
  const configErrors = [
    await error(() => api.updateConfig({ secret: "x" })),
    await error(() => api.updateConfig({ unknown: true })),
    await error(() => api.updateConfig({ maxItems: "wrong" })),
  ];
  await runner.emit({ type: "session_shutdown", reason: "quit" });
  configErrors.push(await error(() => api.updateConfig({ maxItems: 3 })));
  return {
    svc,
    configResults,
    early,
    late,
    commands,
    shortcuts,
    warnings,
    capabilities,
    calls,
    result,
    ui,
    writes,
    configErrors,
  };
}
