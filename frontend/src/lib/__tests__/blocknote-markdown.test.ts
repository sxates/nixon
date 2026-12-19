/**
 * specs/0095: the BlockNote markdown path the summary view relies on
 * (`editor.tryParseMarkdownToBlocks` → blocks → `blocksToMarkdownSafely`), on the real editor.
 * Ported from the never-run upstream Bun test (tests/lib/blocknote-markdown.test.ts) and
 * extended with a real round trip, so a BlockNote upgrade that changes the conversion fails here.
 */
import { afterEach, describe, expect, it, vi } from 'vitest';
import { BlockNoteEditor, type Block } from '@blocknote/core';
import { blocksToMarkdownSafely } from '../blocknote-markdown';

afterEach(() => {
  vi.restoreAllMocks();
});

describe('blocksToMarkdownSafely', () => {
  it('returns markdown when conversion succeeds', async () => {
    const editor = { blocksToMarkdownLossy: vi.fn(async () => '# Summary') };
    const result = await blocksToMarkdownSafely(editor, [] as Block[], { source: 'test-success' });
    expect(result).toEqual({ markdown: '# Summary', ok: true });
    expect(editor.blocksToMarkdownLossy).toHaveBeenCalledTimes(1);
  });

  it('returns the fallback markdown when conversion throws', async () => {
    const error = new Error('conversion failed');
    const editor = {
      blocksToMarkdownLossy: vi.fn(async () => {
        throw error;
      }),
    };
    const consoleError = vi.spyOn(console, 'error').mockImplementation(() => {});
    const result = await blocksToMarkdownSafely(editor, [{ id: 'block-1' }] as unknown as Block[], {
      source: 'test-fallback',
      fallbackMarkdown: 'existing markdown',
    });
    expect(result).toEqual({ markdown: 'existing markdown', ok: false });
    expect(consoleError).toHaveBeenCalledWith('Failed to convert BlockNote blocks to markdown', {
      source: 'test-fallback',
      blocksCount: 1,
      error,
    });
  });

  it('omits markdown when conversion throws without a fallback', async () => {
    const editor = {
      blocksToMarkdownLossy: vi.fn(async () => {
        throw new Error('conversion failed');
      }),
    };
    vi.spyOn(console, 'error').mockImplementation(() => {});
    const result = await blocksToMarkdownSafely(editor, [] as Block[], { source: 'test-empty' });
    expect(result).toEqual({ markdown: undefined, ok: false });
  });
});

describe('BlockNote markdown round trip (real editor)', () => {
  // The shapes a generated summary uses: headings, bullets, numbered steps, inline marks, links.
  const SUMMARY = [
    '# Key decisions',
    '',
    '- Ship the **firmware freeze** on Friday',
    '- Move the *buffer* change to Q1',
    '',
    '## Next steps',
    '',
    '1. Book the room',
    '2. Send the deck to [Alice](https://example.com/alice)',
    '',
    'A closing paragraph with `inline code`.',
  ].join('\n');

  it('keeps headings, lists, marks and links through markdown → blocks → markdown', async () => {
    const editor = BlockNoteEditor.create();
    const blocks = await editor.tryParseMarkdownToBlocks(SUMMARY);
    expect(blocks.map((b) => b.type)).toEqual([
      'heading',
      'bulletListItem',
      'bulletListItem',
      'heading',
      'numberedListItem',
      'numberedListItem',
      'paragraph',
    ]);
    const { markdown, ok } = await blocksToMarkdownSafely(editor, blocks as Block[], {
      source: 'round-trip',
    });
    expect(ok).toBe(true);
    expect(markdown).toMatchSnapshot();
    for (const piece of [
      '# Key decisions',
      '## Next steps',
      '**firmware freeze**',
      '*buffer*',
      '[Alice](https://example.com/alice)',
      '`inline code`',
    ]) {
      expect(markdown).toContain(piece);
    }
  });
});
