import { expect } from '@open-wc/testing';
import type { DiffHunk, DiffLine } from '../../types/git.types.ts';
import { findMovedLines } from '../moved-lines.ts';

function line(origin: DiffLine['origin'], content: string, number: number | null): DiffLine {
  return {
    origin,
    content,
    oldLineNo: origin === 'deletion' ? number : null,
    newLineNo: origin === 'addition' ? number : null,
  };
}

function hunk(lines: DiffLine[]): DiffHunk {
  return { header: '', oldStart: 1, oldLines: 1, newStart: 1, newLines: 1, lines };
}

describe('findMovedLines', () => {
  it('marks consecutive exact moved blocks and alternates stripes', () => {
    const from = line('deletion', 'first block with enough characters', 2);
    const fromNext = line('deletion', 'second line of the block', 3);
    const to = line('addition', from.content, 12);
    const toNext = line('addition', fromNext.content, 13);
    const secondFrom = line('deletion', 'another long moved block here', 20);
    const secondTo = line('addition', secondFrom.content, 5);
    const found = findMovedLines([hunk([from, fromNext, secondFrom]), hunk([secondTo, to, toNext])]);
    expect(found.get(from)).to.deep.equal({ direction: 'from', stripe: 'even' });
    expect(found.get(toNext)).to.deep.equal({ direction: 'to', stripe: 'even' });
    expect(found.get(secondFrom)).to.deep.equal({ direction: 'from', stripe: 'odd' });
    expect(found.get(secondTo)).to.deep.equal({ direction: 'to', stripe: 'odd' });
  });

  it('does not mark short, unchanged-position, unmatched, or context lines', () => {
    const shortFrom = line('deletion', 'short', 1);
    const shortTo = line('addition', 'short', 5);
    const sameFrom = line('deletion', 'long matching line at same position', 8);
    const sameTo = line('addition', sameFrom.content, 8);
    const unmatched = line('deletion', 'a sufficiently long deleted line', 9);
    const context = line('context', 'a sufficiently long deleted line', 10);
    const noNumber = line('addition', unmatched.content, null);
    const punctuationFrom = line('deletion', '{}[]();', 11);
    const punctuationTo = line('addition', punctuationFrom.content, 21);
    expect(findMovedLines([hunk([
      shortFrom, sameFrom, unmatched, punctuationFrom, context, shortTo, sameTo, noNumber, punctuationTo,
    ])]).size).to.equal(0);
  });

  it('pairs repeated lines once and separates noncontiguous blocks', () => {
    const text = 'a repeated line with enough content';
    const from1 = line('deletion', text, 1);
    const from2 = line('deletion', text, 4);
    const extra = line('deletion', text, 5);
    const to1 = line('addition', text, 11);
    const to2 = line('addition', text, 14);
    const found = findMovedLines([hunk([from1, from2, extra, to1, to2])]);
    expect(found.size).to.equal(4);
    expect(found.has(extra)).to.equal(false);
    expect(found.get(to2)?.stripe).to.equal('odd');
  });
});
