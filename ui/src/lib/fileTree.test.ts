import { describe, expect, it } from 'vitest';
import type { FileEntry, InvitePreviewDto } from './api';
import {
  buildFileTree,
  buildFileTreeIndex,
  calculateVirtualWindow,
  clearFileSelection,
  computeScrollTopForIndex,
  computeSelectionAggregates,
  findParentFlatIndex,
  flattenFileTree,
  getNodeCheckState,
  selectAllFiles,
  toggleNodeSelection,
} from './fileTree';
import { mockInvoke } from './mockApi';

function makeLargeFiles(count: number): FileEntry[] {
  const files: FileEntry[] = new Array(count);
  const groups = 20;
  const subs = 5;
  for (let i = 0; i < count; i += 1) {
    const group = String(i % groups).padStart(2, '0');
    const sub = String(Math.floor(i / groups) % subs).padStart(2, '0');
    const name = `file_${String(i).padStart(5, '0')}.bin`;
    files[i] = {
      path: `dataset/group_${group}/sub_${sub}/${name}`,
      size: 1024 + (i % 512),
    };
  }
  return files;
}

describe('fileTree building and flattening', () => {
  it('builds indexed tree with normalized paths, parent links, and DFS leaf ranges', () => {
    const index = buildFileTreeIndex([
      { path: 'README.md', size: 100 },
      { path: '\\clips\\a.mov', size: 500 },
      { path: 'clips//sub/b.mov', size: 700 },
    ]);

    expect(index.totalFiles).toBe(3);
    expect(index.totalSize).toBe(1300);
    expect(index.roots.map((n) => n.name)).toEqual(['clips', 'README.md']);

    const clips = index.nodesById.get('dir:clips')!;
    const sub = index.nodesById.get('dir:clips/sub')!;
    const fileB = index.nodesById.get('file:2')!;

    expect(clips.parentId).toBeNull();
    expect(clips.leafCount).toBe(2);
    expect(clips.size).toBe(1200);
    expect(clips.leafIndices).toEqual([2, 1]);

    expect(sub.parentId).toBe('dir:clips');
    expect(sub.leafCount).toBe(1);
    expect(sub.leafIndices).toEqual([2]);

    expect(fileB.parentId).toBe('dir:clips/sub');
    expect(fileB.leafCount).toBe(1);
    expect(fileB.leafIndices).toEqual([2]);

    expect(buildFileTree([{ path: 'only.txt', size: 42 }])[0].size).toBe(42);
  });

  it('flattens tree respecting collapsed directories and resolves parent indices', () => {
    const index = buildFileTreeIndex([
      { path: 'a/b/c.txt', size: 10 },
      { path: 'a/d.txt', size: 20 },
      { path: 'z.txt', size: 30 },
    ]);

    const expanded = flattenFileTree(index.roots, new Set());
    expect(expanded.map((n) => n.id)).toEqual([
      'dir:a',
      'dir:a/b',
      'file:0',
      'file:1',
      'file:2',
    ]);

    expect(findParentFlatIndex(expanded, 0)).toBe(-1);
    expect(findParentFlatIndex(expanded, 1)).toBe(0);
    expect(findParentFlatIndex(expanded, 2)).toBe(1);
    expect(findParentFlatIndex(expanded, 3)).toBe(0);
    expect(findParentFlatIndex(expanded, 4)).toBe(-1);

    const collapsed = flattenFileTree(index.roots, new Set(['dir:a/b']));
    expect(collapsed.map((n) => n.id)).toEqual(['dir:a', 'dir:a/b', 'file:1', 'file:2']);
  });

  it('handles empty file lists cleanly', () => {
    const index = buildFileTreeIndex([]);
    expect(index.roots).toEqual([]);
    expect(index.totalFiles).toBe(0);
    expect(index.totalSize).toBe(0);

    const aggr = computeSelectionAggregates(index, new Set());
    expect(aggr.selectedCount).toBe(0);
    expect(aggr.selectedBytes).toBe(0);
    expect(aggr.allSelected).toBe(false);
    expect(aggr.someSelected).toBe(false);
  });
});

describe('fileTree selection aggregates and toggling', () => {
  it('tracks checked, indeterminate, and unchecked states across nested folders', () => {
    const index = buildFileTreeIndex([
      { path: 'media/video/one.mp4', size: 1000 },
      { path: 'media/video/two.mp4', size: 2000 },
      { path: 'media/audio/song.wav', size: 500 },
      { path: 'notes.txt', size: 50 },
    ]);

    const mediaDir = index.nodesById.get('dir:media')!;
    const videoDir = index.nodesById.get('dir:media/video')!;
    const audioDir = index.nodesById.get('dir:media/audio')!;
    const videoOne = index.nodesById.get('file:0')!;
    const notes = index.nodesById.get('file:3')!;

    // Start with all selected
    let selected = selectAllFiles(index);
    let aggr = computeSelectionAggregates(index, selected);
    expect(aggr.allSelected).toBe(true);
    expect(aggr.someSelected).toBe(false);
    expect(aggr.selectedCount).toBe(4);
    expect(aggr.selectedBytes).toBe(3550);
    expect(getNodeCheckState(mediaDir, selected, aggr)).toBe('checked');
    expect(getNodeCheckState(videoDir, selected, aggr)).toBe('checked');
    expect(getNodeCheckState(videoOne, selected, aggr)).toBe('checked');

    // Unselect one file inside media/video -> video & media become indeterminate
    selected = toggleNodeSelection(index, selected, videoOne, aggr);
    aggr = computeSelectionAggregates(index, selected);
    expect(aggr.allSelected).toBe(false);
    expect(aggr.someSelected).toBe(true);
    expect(aggr.selectedCount).toBe(3);
    expect(aggr.selectedBytes).toBe(2550);
    expect(getNodeCheckState(videoOne, selected, aggr)).toBe('unchecked');
    expect(getNodeCheckState(videoDir, selected, aggr)).toBe('indeterminate');
    expect(getNodeCheckState(mediaDir, selected, aggr)).toBe('indeterminate');
    expect(getNodeCheckState(audioDir, selected, aggr)).toBe('checked');
    expect(getNodeCheckState(notes, selected, aggr)).toBe('checked');

    // Toggling an indeterminate folder selects all its leaves
    selected = toggleNodeSelection(index, selected, videoDir, aggr);
    aggr = computeSelectionAggregates(index, selected);
    expect(aggr.allSelected).toBe(true);
    expect(aggr.selectedBytes).toBe(3550);
    expect(getNodeCheckState(videoDir, selected, aggr)).toBe('checked');
    expect(getNodeCheckState(mediaDir, selected, aggr)).toBe('checked');

    // Toggling a checked folder unselects all its leaves (without passing aggregates)
    selected = toggleNodeSelection(index, selected, mediaDir);
    aggr = computeSelectionAggregates(index, selected);
    expect(aggr.selectedCount).toBe(1);
    expect(aggr.selectedBytes).toBe(50);
    expect(getNodeCheckState(mediaDir, selected, aggr)).toBe('unchecked');
    expect(getNodeCheckState(videoDir, selected, aggr)).toBe('unchecked');
    expect(getNodeCheckState(audioDir, selected, aggr)).toBe('unchecked');
    expect(getNodeCheckState(notes, selected, aggr)).toBe('checked');

    // Clear all
    selected = clearFileSelection();
    aggr = computeSelectionAggregates(index, selected);
    expect(aggr.selectedCount).toBe(0);
    expect(aggr.selectedBytes).toBe(0);
    expect(aggr.allSelected).toBe(false);
    expect(aggr.someSelected).toBe(false);
  });
});

describe('virtual window calculations', () => {
  it('returns empty window for zero rows', () => {
    expect(
      calculateVirtualWindow({
        totalCount: 0,
        rowHeight: 28,
        scrollTop: 0,
        viewportHeight: 224,
        overscan: 4,
      }),
    ).toEqual({
      startIndex: 0,
      endIndex: 0,
      topSpacerHeight: 0,
      bottomSpacerHeight: 0,
      totalHeight: 0,
    });
  });

  it('renders all rows with zero spacers when list fits inside viewport', () => {
    const win = calculateVirtualWindow({
      totalCount: 5,
      rowHeight: 28,
      scrollTop: 0,
      viewportHeight: 224,
      overscan: 6,
    });
    expect(win).toEqual({
      startIndex: 0,
      endIndex: 5,
      topSpacerHeight: 0,
      bottomSpacerHeight: 0,
      totalHeight: 140,
    });
  });

  it('computes exact visible window, overscan, and spacers at top, middle, and bottom', () => {
    const rowHeight = 28;
    const totalCount = 10_000;
    const viewportHeight = 224; // 8 rows
    const overscan = 5;

    // Top
    const top = calculateVirtualWindow({
      totalCount,
      rowHeight,
      scrollTop: 0,
      viewportHeight,
      overscan,
    });
    expect(top.startIndex).toBe(0);
    expect(top.endIndex).toBe(13); // 8 + 5
    expect(top.topSpacerHeight).toBe(0);
    expect(top.bottomSpacerHeight).toBe((totalCount - 13) * rowHeight);
    expect(
      top.topSpacerHeight + (top.endIndex - top.startIndex) * rowHeight + top.bottomSpacerHeight,
    ).toBe(top.totalHeight);

    // Middle (partially scrolled row: scrollTop = 5000 * 28 + 10)
    const mid = calculateVirtualWindow({
      totalCount,
      rowHeight,
      scrollTop: 5000 * rowHeight + 10,
      viewportHeight,
      overscan,
    });
    // Pixels [5000*28 + 10, 5008*28 + 10) touch rows 5000..5008 inclusive (9 rows)
    expect(mid.startIndex).toBe(4995);
    expect(mid.endIndex).toBe(5014);
    expect(
      mid.topSpacerHeight + (mid.endIndex - mid.startIndex) * rowHeight + mid.bottomSpacerHeight,
    ).toBe(mid.totalHeight);

    // Bottom (and over-scrolled past end, e.g. after collapsing a folder)
    const bottom = calculateVirtualWindow({
      totalCount,
      rowHeight,
      scrollTop: totalCount * rowHeight + 5000,
      viewportHeight,
      overscan,
    });
    expect(bottom.endIndex).toBe(totalCount);
    expect(bottom.startIndex).toBe(totalCount - 8 - overscan);
    expect(bottom.bottomSpacerHeight).toBe(0);
    expect(
      bottom.topSpacerHeight +
        (bottom.endIndex - bottom.startIndex) * rowHeight +
        bottom.bottomSpacerHeight,
    ).toBe(bottom.totalHeight);
  });

  it('computes scrollTop to bring focused row into view', () => {
    // Already visible -> unchanged
    expect(computeScrollTopForIndex(3, 28, 0, 224, 100)).toBe(0);
    // Below viewport -> aligns row bottom to viewport bottom
    expect(computeScrollTopForIndex(10, 28, 0, 224, 100)).toBe(11 * 28 - 224);
    // Above viewport -> aligns row top to viewport top
    expect(computeScrollTopForIndex(2, 28, 500, 224, 100)).toBe(2 * 28);
    // Last row -> clamped to max scroll
    expect(computeScrollTopForIndex(99, 28, 0, 224, 100)).toBe(100 * 28 - 224);
  });
});

describe('10,000-file tree performance and correctness', () => {
  it('handles 10,000 files with fast root selection (< 50 ms) and small virtual slice', () => {
    const files = makeLargeFiles(10_000);
    const index = buildFileTreeIndex(files);
    expect(index.totalFiles).toBe(10_000);
    expect(index.roots).toHaveLength(1);

    const rootDir = index.roots[0];
    expect(rootDir.isDir).toBe(true);
    expect(rootDir.leafCount).toBe(10_000);

    const flat = flattenFileTree(index.roots, new Set());
    expect(flat.length).toBeGreaterThan(10_000);

    const win = calculateVirtualWindow({
      totalCount: flat.length,
      rowHeight: 28,
      scrollTop: 140_000,
      viewportHeight: 224,
      overscan: 6,
    });
    expect(win.endIndex - win.startIndex).toBeLessThanOrEqual(22);

    // Start with all selected
    const allSelected = selectAllFiles(index);
    const initialAggr = computeSelectionAggregates(index, allSelected);
    expect(initialAggr.selectedCount).toBe(10_000);
    expect(initialAggr.selectedBytes).toBe(index.totalSize);
    expect(getNodeCheckState(rootDir, allSelected, initialAggr)).toBe('checked');

    // Measure root deselect + aggregate computation
    const t0 = performance.now();
    const afterDeselect = toggleNodeSelection(index, allSelected, rootDir, initialAggr);
    const aggrAfterDeselect = computeSelectionAggregates(index, afterDeselect);
    const deselectMs = performance.now() - t0;

    expect(afterDeselect.size).toBe(0);
    expect(aggrAfterDeselect.selectedCount).toBe(0);
    expect(aggrAfterDeselect.selectedBytes).toBe(0);
    expect(getNodeCheckState(rootDir, afterDeselect, aggrAfterDeselect)).toBe('unchecked');
    expect(deselectMs).toBeLessThan(50);

    // Measure root re-select + aggregate computation
    const t1 = performance.now();
    const afterReselect = toggleNodeSelection(index, afterDeselect, rootDir, aggrAfterDeselect);
    const aggrAfterReselect = computeSelectionAggregates(index, afterReselect);
    const reselectMs = performance.now() - t1;

    expect(afterReselect.size).toBe(10_000);
    expect(aggrAfterReselect.selectedCount).toBe(10_000);
    expect(aggrAfterReselect.selectedBytes).toBe(index.totalSize);
    expect(getNodeCheckState(rootDir, afterReselect, aggrAfterReselect)).toBe('checked');
    expect(reselectMs).toBeLessThan(50);

    // Measure toggling a single group (500 files) inside the 10,000-file tree
    const group0 = rootDir.children[0];
    expect(group0.leafCount).toBe(500);

    const t2 = performance.now();
    const afterGroupToggle = toggleNodeSelection(index, afterReselect, group0, aggrAfterReselect);
    const aggrAfterGroupToggle = computeSelectionAggregates(index, afterGroupToggle);
    const groupToggleMs = performance.now() - t2;

    expect(aggrAfterGroupToggle.selectedCount).toBe(9_500);
    expect(aggrAfterGroupToggle.selectedBytes).toBe(index.totalSize - group0.size);
    expect(getNodeCheckState(rootDir, afterGroupToggle, aggrAfterGroupToggle)).toBe(
      'indeterminate',
    );
    expect(getNodeCheckState(group0, afterGroupToggle, aggrAfterGroupToggle)).toBe('unchecked');
    expect(getNodeCheckState(rootDir.children[1], afterGroupToggle, aggrAfterGroupToggle)).toBe(
      'checked',
    );
    expect(groupToggleMs).toBeLessThan(50);
  });

  it('exposes large mock invite via mockApi invite_inspect for browser testing', async () => {
    const preview = await mockInvoke<InvitePreviewDto>('invite_inspect', {
      text: 'qbl-mock-big',
    });
    expect(preview.files.length).toBeGreaterThanOrEqual(10_000);
    const sum = preview.files.reduce((acc, f) => acc + f.size, 0);
    expect(preview.size).toBe(sum);
  });

  it('mock:nolist: список не пришёл, но число файлов известно', async () => {
    const preview = await mockInvoke<InvitePreviewDto>('invite_inspect', { text: 'mock:nolist' });
    expect(preview.files_known).toBe(false);
    expect(preview.files).toEqual([]);
    expect(preview.file_count).toBe(104_000);
  });

  it('handles 104,000 files (build, flatten, select all, aggregates) under 1500 ms (SC-001)', () => {
    const count = 104_000;
    const dirs = 200;
    const subs = 5;
    const files: FileEntry[] = new Array(count);
    let expectedSize = 0;

    for (let i = 0; i < count; i += 1) {
      const dir = String(i % dirs).padStart(3, '0');
      const sub = String(Math.floor(i / dirs) % subs).padStart(2, '0');
      const size = 512 + ((i * 7919) % 4_194_304);
      expectedSize += size;
      files[i] = {
        path: `Игра/dir_${dir}/sub_${sub}/file_${i}.bin`,
        size,
      };
    }

    const t0 = performance.now();
    const index = buildFileTreeIndex(files);
    const flat = flattenFileTree(index.roots, new Set());
    const selected = selectAllFiles(index);
    const aggregates = computeSelectionAggregates(index, selected);
    const elapsedMs = performance.now() - t0;

    console.info(
      `[T022] 104,000 files pipeline took ${elapsedMs.toFixed(1)} ms (nodes: ${flat.length})`,
    );

    expect(index.totalFiles).toBe(count);
    expect(index.totalSize).toBe(expectedSize);
    expect(flat.length).toBe(1 + dirs + dirs * subs + count);
    expect(selected.size).toBe(count);
    expect(aggregates.totalFiles).toBe(count);
    expect(aggregates.selectedCount).toBe(count);
    expect(aggregates.selectedBytes).toBe(expectedSize);
    expect(aggregates.allSelected).toBe(true);
    expect(aggregates.someSelected).toBe(false);
    expect(elapsedMs).toBeLessThan(1500);
  });
});
