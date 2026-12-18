import { execFileSync } from 'node:child_process';
import { describe, expect, it } from 'vitest';

describe('extension entry loading', () => {
  it('loads the generated application only when rendering the unchanged report', () => {
    const source = new URL('../src/', import.meta.url).href;
    const output = execFileSync(process.execPath, ['--input-type=module', '--eval', `
      import { existsSync } from 'node:fs';
      import { registerHooks } from 'node:module';

      const source = ${JSON.stringify(source)};
      const generated = new URL('generated/report-app.ts', source).href;
      let generatedLoads = 0;
      registerHooks({
        resolve(specifier, context, nextResolve) {
          if (specifier.startsWith('.') && specifier.endsWith('.js') && context.parentURL?.startsWith(source)) {
            const url = new URL(specifier.slice(0, -3) + '.ts', context.parentURL);
            if (existsSync(url)) return nextResolve(url.href, context);
          }
          return nextResolve(specifier, context);
        },
        load(url, context, nextLoad) {
          if (url === generated) generatedLoads++;
          return nextLoad(url, context);
        },
      });

      const { computeAnalytics, renderReport } = await import(new URL('extension.ts', source));
      const loadsAfterImport = generatedLoads;
      const analytics = {
        ...computeAnalytics([]),
        export: { generatedAt: '2026-09-01T12:00:00.000Z', outputFormats: ['html'] },
      };
      const html = renderReport(analytics);
      const repeated = renderReport(analytics);
      const loadsAfterRender = generatedLoads;
      const assets = await import(generated);
      console.log(JSON.stringify({
        loadsAfterImport,
        loadsAfterRender,
        document: html.startsWith('<!doctype html>'),
        style: html.includes(assets.REPORT_APP_STYLE),
        favicon: html.includes(assets.REPORT_FAVICON),
        script: html.includes(assets.REPORT_APP_SCRIPT.replace(/<\\//gu, '<\\\\/')),
        repeated: repeated === html,
      }));
    `], { encoding: 'utf8' });

    expect(JSON.parse(output)).toEqual({
      loadsAfterImport: 0,
      loadsAfterRender: 1,
      document: true,
      style: true,
      favicon: true,
      script: true,
      repeated: true,
    });
  });
});
