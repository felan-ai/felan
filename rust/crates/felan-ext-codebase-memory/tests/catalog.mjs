export function validationCases({ RAW_TOOL_CATALOG, validateRawArguments }) {
  const rows = [];
  function record(command, args) {
    const row = { command, args };
    try {
      row.result = validateRawArguments(command, args);
    } catch (e) {
      row.error = e.message;
    }
    rows.push(row);
  }
  const minimal = {
    query_graph: { query: 'MATCH (n) RETURN n LIMIT 1' },
    trace_path: { function_name: 'main' },
    get_code_snippet: { qualified_name: 'project.main' },
    search_code: { pattern: 'main' },
  };
  for (const entry of RAW_TOOL_CATALOG) {
    const { name, projectScoped } = entry;
    const args = minimal[name] ?? {};
    record(name, args);
    record(name, { ...args, unexpected: true });
    record(name, { ...args, project: 'current-project' });
    if (projectScoped) record(name, { ...args, project: 1 });
    if (minimal[name]) {
      record(name, {});
      record(name, { [Object.keys(args)[0]]: 42 });
    }
  }
  for (const input of [null, [], 'value', 1, true]) {
    record('search_graph', input);
  }
  for (
    const args of [
      { repo_path: '/repo' },
      { repo_path: '' },
      { repo_path: 1 },
      { mode: 'full' },
      { name: 'override' },
      { persistence: false },
      { target_projects: ['*'] },
    ]
  ) record('index_repository', args);
  for (
    const [command, args] of [
      ['search_graph', { semantic_query: 'word' }],
      ['search_graph', { format: 'xml' }],
      ['query_graph', { query: 'RETURN 1', graph: 'other' }],
      ['trace_path', { function_name: 'main', limit: 5001 }],
      ['get_architecture', { aspects: ['unknown'] }],
      ['check_index_coverage', { paths: Array(129).fill('file.ts') }],
      ['check_index_coverage', { scopes: Array(33).fill('src') }],
      ['check_index_coverage', { scope_limit: 0 }],
      ['check_index_coverage', { scope_offset: -1 }],
      ['detect_changes', { direction: 'sideways' }],
      ['search_code', { pattern: 'main', limit: 0 }],
      ['list_projects', { limit: 501 }],
      ['list_projects', { offset: 0.5 }],
      ['search_code', {
        query: 'FelanExtensionAPI',
        path: 'packages',
        max_results: 100,
      }],
    ]
  ) record(command, args);
  for (
    const name of [
      'delete_project',
      'manage_projects',
      'toString',
      'x'.repeat(10000),
    ]
  ) record(name, { secret: 'private-value' });
  return rows;
}
