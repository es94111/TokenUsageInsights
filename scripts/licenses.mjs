// 收集桌面程式用到的開源套件的授權文字，輸出到 stdout。
// 用法：node scripts/licenses.mjs aarch64-apple-darwin
//
// 只列出會包進執行檔的套件。套件沒有附授權檔時，列出授權名稱、作者與原始碼的位置。
import { execFileSync } from 'node:child_process';
import { readFileSync, readdirSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const target = process.argv[2];
if (!target) throw new Error('請指定平台，例如 aarch64-apple-darwin');
const desktop = join(dirname(fileURLToPath(import.meta.url)), '..', 'desktop');
const args = ['metadata', '--locked', '--format-version', '1', '--filter-platform', target];
const text = execFileSync('cargo', args, { cwd: desktop, maxBuffer: 1 << 28, encoding: 'utf8' });
const { packages, resolve } = JSON.parse(text);
const byId = new Map(packages.map((item) => [item.id, item]));
const nodes = new Map(resolve.nodes.map((node) => [node.id, node]));

const used = new Set();
const waiting = [resolve.root];
while (waiting.length) {
  const id = waiting.pop();
  if (used.has(id)) continue;
  used.add(id);
  for (const { pkg, dep_kinds: kinds } of nodes.get(id).deps) {
    const isMacro = byId.get(pkg).targets.some(({ kind }) => kind.includes('proc-macro'));
    if (!isMacro && kinds.some(({ kind }) => kind === null)) waiting.push(pkg);
  }
}

const isLicense = /^(licen[cs]e|copying|notice|unlicense|copyright)/i;
const texts = new Map();
const missing = [];
for (const id of used) {
  const item = byId.get(id);
  // 本專案自己的授權另外附上。
  if (!item.source) continue;
  if (!item.license && !item.license_file) throw new Error(`${item.name} 沒有標示授權`);
  const name = `${item.name} ${item.version}`;
  const folder = dirname(item.manifest_path);
  const files = readdirSync(folder, { withFileTypes: true }).flatMap((entry) => {
    if (!isLicense.test(entry.name)) return [];
    const path = join(folder, entry.name);
    return entry.isDirectory() ? readdirSync(path).map((file) => join(path, file)) : [path];
  });
  for (const file of files) {
    const body = readFileSync(file, 'utf8').replaceAll('\r\n', '\n').trim();
    texts.set(body, [...(texts.get(body) ?? []), name]);
  }
  if (!files.length) {
    const authors = item.authors.length ? `，作者 ${item.authors.join('、')}` : '';
    missing.push(`${name}：${item.license}${authors}\n  ${item.repository ?? ''}`);
  }
}

const line = '='.repeat(72);
console.log('Token 戰情室使用的開源套件\n');
console.log('每個套件的原始碼都可以在 https://crates.io/crates/<名稱> 取得。\n');
const sorted = [...texts].map(([body, names]) => [names.sort().join('、'), body]);
for (const [names, body] of sorted.sort(([a], [b]) => (a < b ? -1 : 1))) {
  console.log(`${line}\n${names}\n${line}\n\n${body}\n`);
}
console.log(`${line}\n下列套件沒有附上授權檔\n${line}\n\n${missing.sort().join('\n')}`);
