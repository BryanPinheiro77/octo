import { sgrRuns } from './palette.js';

function diffPath(name) {
  if (!name.startsWith('"') || !name.endsWith('"')) return name;
  // Decode Git's C-style path quoting, including UTF-8 bytes written as octal.
  const bytes = [];
  const encoder = new TextEncoder();
  const inner = name.slice(1, -1);
  for (let i = 0; i < inner.length; i++) {
    if (inner[i] === '\\' && /[0-7]/.test(inner[i + 1] || '')) {
      const octal = inner.slice(i + 1).match(/^[0-7]{1,3}/)[0];
      bytes.push(parseInt(octal, 8));
      i += octal.length;
    } else if (inner[i] === '\\') {
      const escaped = inner[++i];
      bytes.push(...encoder.encode(({ t: '\t', n: '\n', r: '\r', b: '\b', f: '\f', v: '\v', a: '\x07' })[escaped] ?? escaped));
    } else {
      const point = String.fromCodePoint(inner.codePointAt(i));
      bytes.push(...encoder.encode(point));
      i += point.length - 1;
    }
  }
  return new TextDecoder().decode(new Uint8Array(bytes));
}

// One pass over the displayed patch; hunk counts keep stat/footer text unaddressable.
export function diffPositions(lines) {
  let path = null;
  let old = 0;
  let next = 0;
  let oldLeft = 0;
  let nextLeft = 0;
  return lines.map((colored) => {
    const text = sgrRuns(colored).map((run) => run.text).join('');
    const hunk = text.match(/^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@/);
    if (hunk) {
      old = Number(hunk[1]);
      oldLeft = Number(hunk[2] ?? 1);
      next = Number(hunk[3]);
      nextLeft = Number(hunk[4] ?? 1);
      return null;
    }
    if (path && text.startsWith('-') && oldLeft > 0) {
      oldLeft--;
      return { path, line: old++, old: true };
    }
    if (path && text.startsWith('+') && nextLeft > 0) {
      nextLeft--;
      return { path, line: next++, old: false };
    }
    if (path && text.startsWith(' ') && oldLeft > 0 && nextLeft > 0) {
      oldLeft--;
      nextLeft--;
      old++;
      return { path, line: next++, old: false };
    }
    if (text.startsWith('diff --git ')) {
      path = null;
      oldLeft = nextLeft = 0;
    } else if (text.startsWith('+++ ')) {
      const name = text.slice(4).split('\t')[0];
      const decoded = diffPath(name);
      path = decoded === '/dev/null' ? path : decoded.replace(/^b\//, '');
      oldLeft = nextLeft = 0;
    } else if (text.startsWith('--- ')) {
      const decoded = diffPath(text.slice(4).split('\t')[0]);
      path = decoded === '/dev/null' ? null : decoded.replace(/^a\//, '');
    }
    return null;
  });
}
