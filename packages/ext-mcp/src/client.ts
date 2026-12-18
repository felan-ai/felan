type McpClientModule = typeof import('@modelcontextprotocol/client');

let loaded: McpClientModule | undefined;
let loading: Promise<McpClientModule> | undefined;

export function loadMcpClient(): Promise<McpClientModule> {
  loading ??= import('@modelcontextprotocol/client').then((client) => {
    loaded = client;
    return client;
  }, (error: unknown) => {
    loading = undefined;
    throw error;
  });
  return loading;
}

// Connection and OAuth paths load the client before SDK errors reach synchronous diagnostics.
export function loadedMcpClient(): McpClientModule | undefined {
  return loaded;
}
