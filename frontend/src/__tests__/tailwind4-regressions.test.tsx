/**
 * specs/0095 final review: regressions from Tailwind 4 / Next 16 / BlockNote 0.58 that the
 * settled-state screenshots cannot see (an animation path, a toast theme, a colour variable that
 * no longer exists, a dev-only bundle setting).
 */
import { describe, expect, it } from 'vitest';
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { resolve } from 'node:path';
import { render } from '@testing-library/react';
import { Dialog, DialogContent, DialogTitle } from '@/components/ui/dialog';

const frontend = resolve(__dirname, '../..');
const css = readFileSync(resolve(frontend, 'src/app/globals.css'), 'utf8');

/** Names of the `@layer` blocks enclosing `index` in `text`, by brace depth. */
function enclosingLayers(text: string, index: number): string[] {
  const stack: Array<string | null> = [];
  const re = /@layer\s+([\w-]+)\s*\{|\{|\}/g;
  let m: RegExpExecArray | null;
  while ((m = re.exec(text)) && m.index < index) {
    if (m[0] === '}') stack.pop();
    else stack.push(m[1] ?? null);
  }
  return stack.filter((s): s is string => s !== null);
}

describe('dialog motion', () => {
  // Tailwind 4 centres with the `translate` property while tw-animate-css's enter/exit keyframes
  // animate `transform`; the two add up, so a slide-from-50% start point flies the dialog in from
  // the upper-left. Fade + zoom only (shadcn's v4 dialog), and the centring stays.
  it('centres with translate and does not slide', () => {
    render(
      <Dialog open>
        <DialogContent>
          <DialogTitle>Title</DialogTitle>
        </DialogContent>
      </Dialog>,
    );
    const content = document.querySelector('[role="dialog"]') as HTMLElement;
    expect(content).toBeTruthy();
    expect(content.className).toContain('translate-x-[-50%]');
    expect(content.className).toContain('zoom-in-95');
    expect(content.className).not.toMatch(/slide-(in-from|out-to)-/);
  });
});

describe('sonner toast theme', () => {
  // Sonner's stylesheet is unlayered; a re-theme inside any @layer loses to it whatever the
  // specificity, and toasts fall back to sonner's own white/black cards.
  it('keeps the toaster re-theme outside every @layer', () => {
    const at = css.indexOf('html [data-sonner-toaster][data-sonner-theme]');
    expect(at).toBeGreaterThan(-1);
    expect(enclosingLayers(css, at)).toEqual([]);
  });
});

describe('BlockNote variables we override exist in the installed BlockNote', () => {
  const bnCss = ['@blocknote/core/style.css', '@blocknote/shadcn/style.css']
    .map((p) => readFileSync(createRequire(resolve(frontend, 'package.json')).resolve(p), 'utf8'))
    .join('\n');
  const ours = [...new Set([...css.matchAll(/(--bn-[\w-]+)\s*:/g)].map((m) => m[1]))];

  it('sets at least one BlockNote variable', () => {
    expect(ours.length).toBeGreaterThan(0);
  });
  it.each(ours.length ? ours : ['(none)'])('%s is a variable BlockNote declares', (name) => {
    expect(bnCss).toContain(`${name}:`);
  });
});

describe('next.config.js dev source maps (WKWebView chunk size)', () => {
  // Next 16 sets `devtool = false` itself and pushes its own EvalSourceMapDevToolPlugin, so pinning
  // `devtool` no longer keeps inline base64 source maps out of dev chunks; the plugin must go.
  class EvalSourceMapDevToolPlugin {}
  class KeepMe {}

  it('drops Next’s eval source-map plugin from the client dev build', () => {
    const nextConfig = createRequire(resolve(frontend, 'package.json'))(resolve(frontend, 'next.config.js'));
    const config = {
      plugins: [new KeepMe(), new EvalSourceMapDevToolPlugin()],
      optimization: {},
      resolve: { alias: {}, fallback: {} },
      devtool: false,
    };
    const out = nextConfig.webpack(config, { isServer: false, dev: true });
    expect(out.plugins.some((p: object) => p instanceof EvalSourceMapDevToolPlugin)).toBe(false);
    expect(out.plugins.some((p: object) => p instanceof KeepMe)).toBe(true);
    expect(out.devtool).toBe(false);
  });

  it('leaves the production build alone', () => {
    const nextConfig = createRequire(resolve(frontend, 'package.json'))(resolve(frontend, 'next.config.js'));
    const config = {
      plugins: [new EvalSourceMapDevToolPlugin()],
      optimization: {},
      resolve: { alias: {}, fallback: {} },
    };
    const out = nextConfig.webpack(config, { isServer: false, dev: false });
    expect(out.plugins).toHaveLength(1);
  });
});
