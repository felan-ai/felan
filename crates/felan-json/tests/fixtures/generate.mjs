// Regenerates stringify.jsonl from Node. Each line holds JSON source text and the JSON.stringify output for it.
import { writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const sources = [
  '1', '1.0', '-0', '0.1', '1e21', '1e-7', '123456789012345680000', '1.5e300', '5e-324', '9007199254740993',
  '-9007199254740993', '18446744073709551615', '0.000001', '0.0000001', '100', '1E3', '-1.50', '2.5e-3', '4.35', '0.30000000000000004',
  '"plain"', '"quote \\" backslash \\\\ slash /"', '"\\u0000\\u0001\\u0008\\u0009\\u000a\\u000b\\u000c\\u000d\\u001f\\u007f"',
  '"\\u2028\\u2029"', '"emoji \\ud83d\\ude00 and é and 日本"', '""',
  'true', 'false', 'null', '[]', '{}', '[1,[2,[3,[]]],{"a":[]}]',
  '{"b":1,"a":2,"c":{"z":1,"y":2}}', '{"a":1,"a":2,"b":3}', '{"2":"x","b":1,"1":"y","a":2}',
  '{"text":"line\\nbreak","n":1.0,"list":[1.0,2.50,-0.0,1e2],"nested":{"k":"v"}}',
  ' { "spaced" : [ 1 , 2 ] } ',
];
const lines = [];
for (const source of sources) {
  const value = JSON.parse(source);
  lines.push(JSON.stringify({ source, compact: JSON.stringify(value), pretty: JSON.stringify(value, null, 2) }));
}
writeFileSync(fileURLToPath(new URL('./stringify.jsonl', import.meta.url)), `${lines.join('\n')}\n`);
