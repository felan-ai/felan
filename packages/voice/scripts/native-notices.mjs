import { readFileSync, readdirSync } from 'node:fs';
import { dirname, join } from 'node:path';

const noticeFile = /^(licen[cs]e|notice|copying|copyright)(?:[_.-]|$)/iu;
const noticeDir = new Set(['licenses', 'third_party', 'vendor', 'opus']);

function noticeFiles(root, path = '', recursive = false) {
  return readdirSync(join(root, path), { withFileTypes: true })
    .sort((a, b) => a.name < b.name ? -1 : a.name === b.name ? 0 : 1)
    .flatMap((entry) => {
      const relative = path ? `${path}/${entry.name}` : entry.name;
      if (entry.isFile() && noticeFile.test(entry.name)) return [relative];
      if (entry.isDirectory() && (recursive || noticeDir.has(entry.name.toLowerCase()))) {
        return noticeFiles(root, relative, true);
      }
      return [];
    });
}

export function nativeNotices(manifests) {
  const notices = ['Third-party notices for felan-voice-helper, the native binary in @felan-ai/voice.'];
  for (const id of [...manifests.keys()].sort()) {
    const manifest = manifests.get(id);
    const root = dirname(manifest);
    const source = readFileSync(manifest, 'utf8');
    const license = /^license\s*=\s*"([^"]+)"/mu.exec(source)?.[1];
    const licenseFile = /^license-file\s*=\s*"([^"]+)"/mu.exec(source)?.[1];
    const files = new Set(noticeFiles(root));
    if (licenseFile) files.add(licenseFile);
    notices.push(`${id}${license ? ` (${license})` : ''}`);
    for (const file of files) notices.push(`${file}\n${readFileSync(join(root, file), 'utf8').trimEnd()}`);
  }
  return `${notices.join('\n\n')}\n`;
}
