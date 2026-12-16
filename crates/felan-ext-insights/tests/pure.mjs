import { createHash } from 'node:crypto';
import { access, mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { basename } from 'node:path';

const pkg = new URL('../../../original/packages/ext-insights/', import.meta.url);
const file = new URL('./fixtures/pure.json', import.meta.url);
const temp = await mkdtemp('/tmp/felan-insights-pure-oracle-');
const modules = ['analytics', 'dashboard', 'data', 'markdown', 'parser', 'rage', 'slicing'];
const suites = ['analytics', 'dashboard', 'markdown', 'parser', 'rage'];
const bytes = value => JSON.stringify(value ?? null);
const hash = value => createHash('sha256').update(bytes(value)).digest('hex');
const asModule = source => `data:text/javascript;base64,${Buffer.from(source).toString('base64')}`;
const now = '2026-01-08T12:00:00.000Z';

try {
  for (const [k,d] of Object.entries({ HOME:'home', FELAN_AGENT_DIR:'agent', PI_CODING_AGENT_DIR:'pi', TMPDIR:'tmp' })) {
    process.env[k] = `${temp}/${d}`;
    await mkdir(process.env[k]);
  }
  process.env.TZ = 'UTC';
  const dist = name => new URL(`dist/${name}.js`,pkg);
  await access(dist('extension'));
  const { default: ts } = await import('../../../original/node_modules/typescript/lib/typescript.js');
  const { expect } = await import('../../../original/node_modules/vitest/dist/index.js');
  const check = value => new Proxy(expect(value), {get(target,key) {
    if (key !== 'toMatchRecordedInlineSnapshot') return Reflect.get(target,key);
    return snapshot => {
      const indent = /^\n( +)/.exec(snapshot)[1].length;
      const expected = snapshot.trimEnd().split('\n').slice(1).map(line => line.slice(indent)).join('\n').slice(1,-1);
      expect(value).toBe(expected);
    };
  }});
  const OriginalDate = Date;
  globalThis.Date = class FixedDate extends OriginalDate {
    constructor(...args) { super(...(args.length === 0 ? [now] : args)); }
    static now() { return new OriginalDate(now).getTime(); }
  };
  const originals = Object.fromEntries(await Promise.all(modules.map(async name => [name, await import(dist(name))])));
  const rows = [];
  let calls, tests, cleanup, large;
  globalThis.insightsOracle = {
    expect:check,
    afterEach: fn => cleanup.push(fn),
    describe: (_name,fn) => fn(),
    it: (name,fn) => tests.push({name,fn}),
    originals,
    call(module, name, args) {
      let recordedArgs = args;
      if (name === 'parseSessionTranscript' || name === 'parseSessionEvents') recordedArgs = [args[0],basename(args[1])];
      const record = {op:`${module}.${name}`,args:recordedArgs};
      if (large) {
        if (name === 'buildInsightsDashboard') {
          record.args = [ { large:true, path:args[0].path, generatedAt:args[0].generatedAt }, args[1] ];
        } else if (name === 'encodeInsightsDashboard') {
          record.args = [];
        } else if (name !== 'insightsRangeOptions') {
          return originals[module][name](...args);
        }
      }
      // Copy inputs before calling helpers that mutate parsed records.
      record.args = JSON.parse(bytes(record.args));
      try {
        const result = originals[module][name](...args);
        const output = bytes(result);
        if (large || output.length > 20000) record.sha256 = hash(result);
        else record.output = JSON.parse(output);
        calls.push(record);
        return result;
      } catch (error) {
        record.error = error.message;
        calls.push(record);
        throw error;
      }
    },
  };
  const testModule = asModule('export const {expect,afterEach,describe,it}=globalThis.insightsOracle;');
  const wrappers = Object.fromEntries(modules.map(module => [module, asModule(Object.entries(originals[module]).map(([name,value]) => typeof value === 'function'
    ? `export const ${name}=(...args)=>globalThis.insightsOracle.call(${JSON.stringify(module)},${JSON.stringify(name)},args);`
    : `export const ${name}=globalThis.insightsOracle.originals[${JSON.stringify(module)}][${JSON.stringify(name)}];`).join('\n'))]));
  for (const suite of suites) {
    tests=[]; cleanup=[];
    const source = await readFile(new URL(`test/${suite}.test.ts`,pkg),'utf8');
    const compiled = ts.transpileModule(source,{compilerOptions:{target:ts.ScriptTarget.ESNext,module:ts.ModuleKind.ESNext}}).outputText;
    const script = compiled.replace(/from (['"])(vitest|\.\.\/src\/(\w+)\.js)\1/g,(_,quote,path,name) => `from ${quote}${path === 'vitest' ? testModule : wrappers[name]}${quote}`);
    await import(asModule(script.replaceAll('.toMatchInlineSnapshot(','.toMatchRecordedInlineSnapshot(')));
    for (const {name,fn} of tests) {
      calls=[];
      large=name.includes('large three-year history');
      try { await fn(); }
      finally { for (const reset of cleanup) await reset(); }
      if (!calls.length && suite === 'rage') {
        calls.push({op:'rage.wordlist',args:[],output:originals.rage.RAGE_WORDLIST});
      }
      rows.push({file:`${suite}.test.ts`,name,calls});
    }
  }
  const output = JSON.stringify({now,rows},null,2)+'\n';
  if (process.argv.includes('--write')) await writeFile(file,output);
  else if (await readFile(file,'utf8') !== output) throw Error('Stale Insights pure fixture');
} catch (error) {
  if (error.code === 'ENOENT' && error.path.includes('/dist/') || error.code === 'ERR_MODULE_NOT_FOUND' && /\/dist\/|package '(?:typescript|vitest)'/.test(error.message)) {
    console.error(`Skipping live Insights pure oracle: ${error.message}`);
  } else throw error;
} finally {
  await rm(temp,{recursive:true,force:true});
}
