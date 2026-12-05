import { writeFileSync } from 'node:fs';
import { parseEnv } from 'node:util';

if (process.versions.node.split('.')[0] !== '22') throw Error('Run with Node 22');

const inputs = [
  '', ' \r\n \t', '# comment\r\n', 'EMPTY=', 'EMPTY=""', "EMPTY=''", 'EMPTY=``',
  'USER=John Doe', '  A\t = \t x ', 'export A=1\nexport    B=2\nexport\tC=3',
  'Export A=1\nexport =2\nexport export A=3\nexport\t B=4',
  'X=first\nA=B\nX=last', 'one=1\ntwo=2\r\nthree=3\r\nfour=\r5',
  'A="  first\r\n second  "\nB=2', "A='first\r\nsecond'\nB=`two\nmore`",
  "A='x\\ny\\tz#='\nB=\"x\\ny\\tz#=\"\nC=`x\\ny\\tz#=`", 'A="x\\"y"\nB=2',
  'A=foo#comment\nB=x = y # z\nC=#empty\n# X=1\nD=x#x=1',
  'A="foo" ignored\nB="foo"C=x', 'A="dangling#text  \nB=2',
  "A='dangling  \nB=2", 'A=`dangling #still a value', 'A="\\\\n\\n"',
  'A=\nB=2\nC= \nD=3\nE=\t\nF=4', 'A=\r\nB=2\nC=\t\r\nD=3',
  'A= \n# comment\nB=2', 'A= \n\t \n  B=2', 'A= \n"quoted"\nB=2',
  'A= \n  unclosed "\nB=2', 'A=\t\t #hi\nB=2', 'A= \n \n',
  'no assignment\n=empty key\n\t=blank key\n==another\nA=2\nB',
  'key\n=next line\nA=2', ' key#part=foo\n#skipped=bar',
  'À=ø\n𝑎=🚲\n2KEY=40\nA.B=10\nA-B=20\nB C=30',
  '1=one\n10=ten\n0=zero\n01=leading zero\nA=one',
  '\uFEFFX=a\n\u00A0Y=b\nZ=\u00A0foo\u00A0',
  'X\u000B = \u000Ca\u000B', 'X\u0000Y=a\u0000b', '\u0000=empty key\nX=\u0000',
  '__proto__=x\nconstructor=y\ntoString=custom\nprototype=k',
  'X="\r\r"\nY=\r', 'X=it’s quoted\n"A"=kept',
  'A=bad\rkey\nexport\r B=quoted\nA=last',
  '=', '==abc=def', '=\nA=B', ' = \nY=2', 'export X=', 'export X=\nY=2',
  'export X=\t\nY=2', 'export X=#c',
  '# comment\n #A=B', 'A=\n #X=Z', 'A="b"\n #X=Z', 'A="b\n #X=Z',
];

writeFileSync(new URL('cases.json', import.meta.url),
  JSON.stringify(inputs.map(input => ({ input, expected: parseEnv(input) })), null, 2) + '\n');
