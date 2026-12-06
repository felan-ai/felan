import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
import { realpath, writeFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { core } from '../scripts/reference.mjs';

const require = createRequire(await realpath(fileURLToPath(new URL('model-resolver.js', core))));
assert.equal(require('minimatch/package.json').version, '11.0.9');
const { minimatch } = require('minimatch');
const paths = [
  '', '/', '//', 'a', 'b', 'c', 'd', 'x', 'y', 'z', '-', '.', '..', '.a', '.js', '.a.js',
  'team', 'team/', '/team', '//team//', 'team/a', 'TEAM/A', '/team/a', 'team/a/',
  'team//a', 'team/.a', 'team/../a', 'team/a/b', 'team/a/b/', 'team/a/.b',
  'team/x', 'team/x/y', 'team/x/../y', 'a/b', 'a/b/c', 'a/*', 'a/?', 'a/[x]',
  'bar.foo', 'bar.bar', 'foo', 'foos', 'bar', 'baz', 'foobar', 'foobaz', 'foo.js', 'bar.js',
  'abcay', 'abcax', 'aa', 'ax', 'ab', 'abb', 'aabb', 'ac', 'abc', 'a(b', 'b)',
  'a?(b', 'a?(bcc', '@(a', '@(a|b/c)/x', 'a/b/y', 'c)/x',
  'x{a}y', 'x{b}y', 'x{1}y', 'xa', 'xb', 'x}', 'a}c', 'abc', 'a}}c',
  'x-02', 'x-01', 'x00', 'x01', 'x02', 'x03', 'x04', 'x05', 'x08', 'x1025', 'x4096',
  'x-2', 'x-1', 'x0', 'x1', 'x2', 'x3', 'x4', 'x5', 'x8', 'x-0',
  '${x,y}', '${x,y}z', '${1..3}', '{}', '{a}', '{x,y}', 'a{b}', 'a{2..}b', 'a{b}c',
  '{', '}', '[', ']', '[]', '[abc', '[!]', '#abc', '!abc', '\\', 'x\\', 'x\\a',
  'é', 'e\u0301', 'Ömega', 'K', 'k', 'Σ', 'σ', 'ς', 'µ', 'Μ', 'ß', 'ẞ', 'ss', '😀',
  'i', 'I', 'İ', 'ı', 'Ⅶ', '５', '1', ' ', '\t', '\n', '\u0001', '\u200d', '_', '$',
  'a|b', 'a😀b', 'a\nb', 'A/A', 'a/-', 'team/a.js', 'abbbbbc',
];
const patterns = [
  '', '#*', '\\#*', '!*', '!!*', '!!!team/*', '!', '!!', '!#*',
  '*', '?', '??', '*.*', 'a*b', 'a**b', 'bar.foo', 'bar.*', '*.+(bar|foo)',
  '**', '**/**', '**/a', 'team/**', 'team/**/a', 'team/**/**/a', 'team/**/y',
  '**/a/**', '**/.a', '**/.*', '**/..', 'team//*/', 'team//*', 'team/*/../y',
  'team/**/../y', 'team/./*', 'team/**/', '*/', '/*', '//?', 'a/**/y',
  'a/*', 'a/*/**', 'a/\\*', 'a/\\?', 'a/\\[x\\]', 'a/[*]',
  'x\\', 'x\\a', 'x\\\\a', '\\', '[\\\\]', 'a\\|b', 'a|b',
  '[a-c]', '[!a-c]', '[^a-c]', '[.]', '\\.*', '[]a]', '[a-]', '[-a]', '[z-a]',
  '[z-ax]', '[a-a]', '[[]', '[[=e=]]', '[[.ch.]]', '[a-[:alpha:]]', '[!]', '[]', '[abc',
  '[a[[:invalid:]]', '[a&~]', '[\\]]', '[😀]', '[a\\-c]', '[[:graph:][:blank:]]',
  '[![:graph:]x]', '[[:alpha:][:digit:]]', '[a[:punct:]]', '[![:ascii:]]',
  ...'alnum alpha ascii blank cntrl digit graph lower print punct space upper word xdigit'
    .split(' ').map(s => `[[:${s}:]]`),
  'öM*', 'K', '[K]', '[A-Z]', 'Σ', '[Σ]', '[µ]', 'ß', 'İ', 'é', '?\u0301',
  '@(foo|bar)*', '?(a|b)c', '*(a|b)c', '+(a|b)c', '@(a|b)c', '@(a|)', '*()', '+()',
  'a!(b)c', 'a!(*|b)c', 'a!(|b)c', 'a*a!(y|z)', '@(!(foo)|foo).js', '@(a!(b)|b)?',
  '!(a|b)', '!(a|b)*', '@(!(.a|js)@(.*))', '@(.?|a)', '?(x).js', '*.js', '*(a).js',
  '@(.*|*)', '*(a|[c-d]|+(x|y|z))z', 'a?(b*', 'a+(b|c*', '@(a|b/c)/*',
  '@(a|(b))', '@(a|b', '+(a|{b),c)}', 'a@(b\\|c|c)', '@(a|!(b|!(c)))',
  'x{1..5}', 'x{5..1..2}', 'x{1..5..-2}', 'x{1..3..0}', 'x{-2..2}', 'x{-02..02}',
  'x{1..5..02}', 'x{1..01}', 'x{1..5..foo}', '{a..d..2}', '{d..a}', '{Z..b}',
  'x{{a,b}}y', 'x{{1..2}}y', 'x{a,{b,c}}', 'x{{a,b},c}', 'x{,a}', '{,}',
  'x{a},b}', 'a{},b}c', '{},a}b', '{a}}},b}', '{a,b', '{{a,b}',
  '${x,y}', '${x,y}{z,zz}', '${1..3}', '\\{x,y\\}', 'a{2..}b', 'a{b}c',
  'a{b}{c,d}', '{a\\,b,c}', '{a,b/c}/y', '{*.js,*.foo}',
  'x{1..4096}*', '!x{1..4096}*',
  { prefix: 'x', char: 'é', count: 32768, suffix: '*' },
];
const cases = patterns.map(pattern => ({
  pattern,
  matches: paths.flatMap((id, i) => minimatch(id, typeof pattern === 'string' ? pattern : pattern.prefix + pattern.char.repeat(pattern.count) + pattern.suffix, { nocase: true }) ? [i] : []),
}));
const recording = `{"paths":${JSON.stringify(paths)},\n"cases":[\n${cases.map(c => JSON.stringify(c)).join(',\n')}\n]}\n`;
if (process.argv.includes('--write')) {
  await writeFile(new URL('scope.json', import.meta.url), recording, { flag: 'wx' });
} else {
  process.stdout.write(recording);
}
