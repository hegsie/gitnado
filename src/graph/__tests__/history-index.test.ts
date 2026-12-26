import { expect } from '@open-wc/testing';
import { HistoryIndex } from '../history-index.ts';
import { commit, nestedHistory, oid } from './history-fixture.ts';

describe('HistoryIndex', () => {
  const tag = { name: 'refs/tags/v1', shorthand: 'v1', refType: 'tag', isHead: false } as const;
  const head = { name: 'HEAD', shorthand: 'HEAD', refType: 'detachedHead', isHead: true } as const;
  const branch = {
    name: 'refs/heads/topic',
    shorthand: 'topic',
    refType: 'localBranch',
    isHead: false,
  } as const;
  const remote = {
    name: 'refs/remotes/up/tip',
    shorthand: 'up/tip',
    refType: 'remoteBranch',
    isHead: false,
  } as const;
  let history: HistoryIndex;

  beforeEach(() => {
    history = new HistoryIndex();
  });

  it('keeps ordered parents and the nested audit path despite clock skew', () => {
    history.replace(nestedHistory(), {});
    expect(history.ancestry([oid(22)]).loaded.size).to.equal(22);
    expect(history.byOid.get(oid(21))!.parentIds).to.deep.equal([oid(19), oid(20)]);
    expect(history.childrenOf(oid(17))).to.have.members([oid(18), oid(20)]);
    expect(history.childrenOf(oid(20))).to.deep.equal([oid(21)]);
    expect(history.childrenOf(oid(21))).to.deep.equal([oid(22)]);
    expect(history.childrenOf(oid(22))).to.be.empty;

    const nested = history.mergeAncestry(oid(21))!;
    expect([...nested.incoming]).to.deep.equal([oid(20)]);
    expect([...nested.shared]).to.have.members([17, 16, 1].map(oid));
    expect(nested.missing.size).to.equal(0);
    const outer = history.mergeAncestry(oid(22))!;
    expect([...outer.incoming]).to.have.members([21, 20, 19, 18, 17, 16].map(oid));
    expect([...outer.shared]).to.deep.equal([oid(1)]);
    expect(history.mergeAncestry(oid(12))!.incoming.has(oid(9))).to.equal(true);
    expect(history.mergeAncestry(oid(15))!.incoming.has(oid(14))).to.equal(true);
  });

  it('counts overlapping octopus contributions once across independent roots', () => {
    history.replace(
      [commit(6, 1, 4, 5), commit(5, 3), commit(4, 3, 1), commit(3, 2), commit(2), commit(1)],
      {},
    );
    const result = history.mergeAncestry(oid(6))!;
    expect([...result.incoming]).to.have.members([2, 3, 4, 5].map(oid));
    expect([...result.shared]).to.deep.equal([oid(1)]);
    expect(history.mergeAncestry(oid(3))).to.be.null;
    expect(history.mergeAncestry(oid(7))).to.be.null;
  });

  it('keeps page boundaries explicit and invalidates reverse edges on append and replacement', () => {
    history.replace([commit(5, 2, 4), commit(4, 3)], {});
    const first = history.revision;
    expect([...history.mergeAncestry(oid(5))!.missing]).to.have.members([oid(2), oid(3)]);
    expect(history.childrenOf(oid(2))).to.deep.equal([oid(5)]);
    history.append([commit(4, 3), commit(3, 2), commit(2)]);
    expect(history.revision).to.be.greaterThan(first);
    expect(history.childrenOf(oid(2))).to.have.members([oid(5), oid(3)]);
    expect(history.childrenOf(oid(3))).to.deep.equal([oid(4)]);
    expect(history.mergeAncestry(oid(5))!.missing.size).to.equal(0);
    const second = history.revision;
    history.replace([], {});
    expect(history.revision).to.be.greaterThan(second);
    expect(history.childrenOf(oid(2))).to.be.empty;
    expect(history.byOid.size).to.equal(0);
    expect([...history.ancestry([oid(5)]).missing]).to.deep.equal([oid(5)]);
  });

  it('resolves the primary and ordered comparison by full OID, never by subject or prefix', () => {
    history.replace(nestedHistory(), { [oid(14)]: [tag], [oid(20)]: [head] });
    const selected = new Set([oid(9), oid(14), oid(20)]);
    const detail = history.resolveSelection(oid(14), selected);
    expect(detail.commit!.oid).to.equal(oid(14));
    expect(detail.refs).to.deep.equal([tag]);
    expect(detail.commits.map((c) => c.oid)).to.deep.equal([...selected]);
    expect(history.resolveSelection(oid(9), selected).refs).to.be.empty;
    const prefix = detail.commit!.shortId;
    expect(history.resolveSelection(prefix, new Set([prefix, oid(9)]))).to.deep.equal({
      commit: null,
      commits: [commit(9, 8)],
      refs: [],
    });
    expect(history.resolveSelection(undefined, new Set())).to.deep.equal({
      commit: null,
      commits: [],
      refs: [],
    });
  });

  it('walks visible refs, tags and detached HEAD without removing hidden objects', () => {
    history.replace([commit(5, 1), commit(4, 1), commit(3, 1), commit(2, 1), commit(1)], {
      [oid(5)]: [branch],
      [oid(4)]: [remote],
      [oid(3)]: [tag],
      [oid(2)]: [head],
    });
    expect(history.headOid).to.equal(oid(2));
    expect(history.visibleOids(new Set())).to.be.null;
    expect([...history.visibleOids(new Set(['topic']))!]).to.have.members([1, 2, 3, 4].map(oid));
    expect([...history.visibleOids(new Set(['up/tip']))!]).to.have.members([1, 2, 3, 5].map(oid));
    expect(history.byOid.has(oid(5))).to.equal(true);
    history.replace([commit(1)], { [oid(1)]: [branch] });
    expect(history.headOid).to.be.undefined;
    expect(history.visibleOids(new Set(['topic']))!.size).to.equal(0);
    history.replace([commit(1)], { [oid(1)]: [tag] });
    expect(history.refsByCommit).to.deep.equal({ [oid(1)]: [tag] });
    expect(history.visibleOids(new Set(['topic']))).to.be.null;
  });
});
