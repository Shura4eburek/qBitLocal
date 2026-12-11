import type { FileEntry } from './api';

export type NodeCheckState = 'unchecked' | 'indeterminate' | 'checked';

export interface FileTreeNode {
  id: string;
  name: string;
  isDir: boolean;
  depth: number;
  size: number;
  /** Original index in InvitePreviewDto.files (only for leaf files). */
  fileIndex?: number;
  /** Parent directory id, or null for root-level nodes. */
  parentId: string | null;
  /** Total number of descendant leaf files (1 for leaf files). */
  leafCount: number;
  /** Contiguous [leafStart, leafEnd) range in FileTreeIndex.leafOrder. */
  leafStart: number;
  leafEnd: number;
  /** All descendant file indices (for folders) or [fileIndex] (for files). */
  readonly leafIndices: number[];
  children: FileTreeNode[];
}

export interface FileTreeIndex {
  /** Top-level tree nodes. */
  roots: FileTreeNode[];
  /** O(1) lookup for any node by id. */
  nodesById: ReadonlyMap<string, FileTreeNode>;
  /** All directory nodes in bottom-up (post-order) order for O(V) aggregation. */
  dirsPostOrder: readonly FileTreeNode[];
  /** Leaf file indices in DFS traversal order. */
  leafOrder: readonly number[];
  /** Size in bytes indexed by original fileIndex. */
  fileSizes: readonly number[];
  /** Total number of files in the tree. */
  totalFiles: number;
  /** Total size in bytes of all files. */
  totalSize: number;
}

export interface SelectionAggregates {
  /** Number of selected files. */
  selectedCount: number;
  /** Total size in bytes of selected files. */
  selectedBytes: number;
  /** Total number of files in the tree. */
  totalFiles: number;
  allSelected: boolean;
  someSelected: boolean;
  /** Selected descendant file count per directory id (omits zero-count dirs). */
  dirSelectedCounts: ReadonlyMap<string, number>;
}

export const DEFAULT_VIRTUAL_OVERSCAN = 6;

export interface VirtualWindowParams {
  totalCount: number;
  rowHeight: number;
  scrollTop: number;
  viewportHeight: number;
  overscan?: number;
}

export interface VirtualWindow {
  /** Inclusive start index of rows to render. */
  startIndex: number;
  /** Exclusive end index of rows to render. */
  endIndex: number;
  /** Height of the top spacer in pixels. */
  topSpacerHeight: number;
  /** Height of the bottom spacer in pixels. */
  bottomSpacerHeight: number;
  /** Total virtual content height in pixels (totalCount * rowHeight). */
  totalHeight: number;
}

interface BuildFile {
  id: string;
  name: string;
  size: number;
  fileIndex: number;
}

interface BuildDir {
  id: string;
  name: string;
  dirs: Map<string, BuildDir>;
  files: BuildFile[];
}

const nameCollator = new Intl.Collator(undefined);

function compareByName(a: { name: string }, b: { name: string }): number {
  return nameCollator.compare(a.name, b.name);
}

export function buildFileTreeIndex(files: readonly FileEntry[]): FileTreeIndex {
  const root: BuildDir = { id: '', name: '', dirs: new Map(), files: [] };
  const fileSizes: number[] = new Array(files.length);
  let totalSize = 0;

  for (let index = 0; index < files.length; index += 1) {
    const entry = files[index];
    fileSizes[index] = entry.size;
    totalSize += entry.size;

    const normalized = entry.path.replace(/\\/g, '/').replace(/^\/+/, '');
    const parts = normalized.split('/').filter(Boolean);
    const fileName = parts.pop() ?? entry.path;

    let current = root;
    let prefix = '';
    for (let p = 0; p < parts.length; p += 1) {
      const dirName = parts[p];
      prefix = prefix ? `${prefix}/${dirName}` : dirName;
      let next = current.dirs.get(dirName);
      if (!next) {
        next = { id: `dir:${prefix}`, name: dirName, dirs: new Map(), files: [] };
        current.dirs.set(dirName, next);
      }
      current = next;
    }

    current.files.push({
      id: `file:${index}`,
      name: fileName,
      size: entry.size,
      fileIndex: index,
    });
  }

  const leafOrder: number[] = [];
  const nodesById = new Map<string, FileTreeNode>();
  const dirsPostOrder: FileTreeNode[] = [];

  function finalize(dir: BuildDir, depth: number, parentId: string | null): FileTreeNode[] {
    const dirNodes: FileTreeNode[] = [];
    const sortedDirs = Array.from(dir.dirs.values()).sort(compareByName);

    for (let i = 0; i < sortedDirs.length; i += 1) {
      const sub = sortedDirs[i];
      const leafStart = leafOrder.length;
      const children = finalize(sub, depth + 1, sub.id);
      const leafEnd = leafOrder.length;
      let size = 0;
      for (let c = 0; c < children.length; c += 1) {
        size += children[c].size;
      }

      const dirNode: FileTreeNode = {
        id: sub.id,
        name: sub.name,
        isDir: true,
        depth,
        size,
        parentId,
        leafCount: leafEnd - leafStart,
        leafStart,
        leafEnd,
        get leafIndices() {
          return leafOrder.slice(leafStart, leafEnd);
        },
        children,
      };
      dirNodes.push(dirNode);
      nodesById.set(dirNode.id, dirNode);
      dirsPostOrder.push(dirNode);
    }

    const sortedFiles = dir.files.length > 1 ? [...dir.files].sort(compareByName) : dir.files;
    const fileNodes: FileTreeNode[] = new Array(sortedFiles.length);

    for (let i = 0; i < sortedFiles.length; i += 1) {
      const file = sortedFiles[i];
      const leafStart = leafOrder.length;
      leafOrder.push(file.fileIndex);
      const leafEnd = leafOrder.length;

      const fileNode: FileTreeNode = {
        id: file.id,
        name: file.name,
        isDir: false,
        depth,
        size: file.size,
        fileIndex: file.fileIndex,
        parentId,
        leafCount: 1,
        leafStart,
        leafEnd,
        get leafIndices() {
          return leafOrder.slice(leafStart, leafEnd);
        },
        children: [],
      };
      fileNodes[i] = fileNode;
      nodesById.set(fileNode.id, fileNode);
    }

    return dirNodes.length === 0
      ? fileNodes
      : fileNodes.length === 0
        ? dirNodes
        : [...dirNodes, ...fileNodes];
  }

  const roots = finalize(root, 0, null);

  return {
    roots,
    nodesById,
    dirsPostOrder,
    leafOrder,
    fileSizes,
    totalFiles: files.length,
    totalSize,
  };
}

export function buildFileTree(files: readonly FileEntry[]): FileTreeNode[] {
  return buildFileTreeIndex(files).roots;
}

export function flattenFileTree(
  nodes: readonly FileTreeNode[],
  collapsedDirs: ReadonlySet<string>,
): FileTreeNode[] {
  const result: FileTreeNode[] = [];
  const stack: FileTreeNode[] = [];
  for (let i = nodes.length - 1; i >= 0; i -= 1) {
    stack.push(nodes[i]);
  }
  while (stack.length > 0) {
    const node = stack.pop()!;
    result.push(node);
    if (node.isDir && !collapsedDirs.has(node.id)) {
      const { children } = node;
      for (let i = children.length - 1; i >= 0; i -= 1) {
        stack.push(children[i]);
      }
    }
  }
  return result;
}

export function selectAllFiles(index: FileTreeIndex): Set<number> {
  const next = new Set<number>();
  for (let i = 0; i < index.totalFiles; i += 1) {
    next.add(i);
  }
  return next;
}

export function clearFileSelection(): Set<number> {
  return new Set<number>();
}

export function computeSelectionAggregates(
  index: FileTreeIndex,
  selected: ReadonlySet<number>,
): SelectionAggregates {
  const { totalFiles, fileSizes, dirsPostOrder } = index;
  const dirSelectedCounts = new Map<string, number>();

  if (totalFiles === 0 || selected.size === 0) {
    return {
      selectedCount: 0,
      selectedBytes: 0,
      totalFiles,
      allSelected: false,
      someSelected: false,
      dirSelectedCounts,
    };
  }

  let selectedCount = 0;
  let selectedBytes = 0;
  for (const idx of selected) {
    if (idx >= 0 && idx < fileSizes.length) {
      selectedCount += 1;
      selectedBytes += fileSizes[idx];
    }
  }

  if (selectedCount === totalFiles) {
    for (let i = 0; i < dirsPostOrder.length; i += 1) {
      const dir = dirsPostOrder[i];
      if (dir.leafCount > 0) {
        dirSelectedCounts.set(dir.id, dir.leafCount);
      }
    }
  } else if (selectedCount > 0) {
    for (let i = 0; i < dirsPostOrder.length; i += 1) {
      const dir = dirsPostOrder[i];
      const { children } = dir;
      let count = 0;
      for (let c = 0; c < children.length; c += 1) {
        const child = children[c];
        if (child.isDir) {
          count += dirSelectedCounts.get(child.id) ?? 0;
        } else if (child.fileIndex !== undefined && selected.has(child.fileIndex)) {
          count += 1;
        }
      }
      if (count > 0) {
        dirSelectedCounts.set(dir.id, count);
      }
    }
  }

  return {
    selectedCount,
    selectedBytes,
    totalFiles,
    allSelected: totalFiles > 0 && selectedCount === totalFiles,
    someSelected: selectedCount > 0 && selectedCount < totalFiles,
    dirSelectedCounts,
  };
}

export function getNodeCheckState(
  node: FileTreeNode,
  selected: ReadonlySet<number>,
  aggregates: SelectionAggregates,
): NodeCheckState {
  if (!node.isDir) {
    return node.fileIndex !== undefined && selected.has(node.fileIndex) ? 'checked' : 'unchecked';
  }
  if (node.leafCount === 0) return 'unchecked';
  const count = aggregates.dirSelectedCounts.get(node.id) ?? 0;
  if (count === 0) return 'unchecked';
  if (count >= node.leafCount) return 'checked';
  return 'indeterminate';
}

export function toggleNodeSelection(
  index: FileTreeIndex,
  selected: ReadonlySet<number>,
  node: FileTreeNode,
  aggregates?: SelectionAggregates,
): Set<number> {
  if (!node.isDir) {
    const next = new Set(selected);
    if (node.fileIndex !== undefined) {
      if (next.has(node.fileIndex)) {
        next.delete(node.fileIndex);
      } else {
        next.add(node.fileIndex);
      }
    }
    return next;
  }

  if (node.leafCount === 0) {
    return new Set(selected);
  }

  const { leafOrder, totalFiles } = index;
  let allNodeLeavesSelected: boolean;
  if (aggregates) {
    allNodeLeavesSelected = getNodeCheckState(node, selected, aggregates) === 'checked';
  } else {
    allNodeLeavesSelected = true;
    for (let i = node.leafStart; i < node.leafEnd; i += 1) {
      if (!selected.has(leafOrder[i])) {
        allNodeLeavesSelected = false;
        break;
      }
    }
  }

  if (node.leafCount === totalFiles) {
    return allNodeLeavesSelected ? clearFileSelection() : selectAllFiles(index);
  }

  const next = new Set(selected);
  if (allNodeLeavesSelected) {
    for (let i = node.leafStart; i < node.leafEnd; i += 1) {
      next.delete(leafOrder[i]);
    }
  } else {
    for (let i = node.leafStart; i < node.leafEnd; i += 1) {
      next.add(leafOrder[i]);
    }
  }
  return next;
}

export function calculateVirtualWindow(params: VirtualWindowParams): VirtualWindow {
  const totalCount = Math.max(0, Math.floor(params.totalCount));
  const rowHeight =
    Number.isFinite(params.rowHeight) && params.rowHeight > 0 ? params.rowHeight : 1;
  const overscan = Math.max(0, Math.floor(params.overscan ?? DEFAULT_VIRTUAL_OVERSCAN));
  const totalHeight = totalCount * rowHeight;

  if (totalCount === 0) {
    return {
      startIndex: 0,
      endIndex: 0,
      topSpacerHeight: 0,
      bottomSpacerHeight: 0,
      totalHeight: 0,
    };
  }

  const viewportHeight =
    Number.isFinite(params.viewportHeight) && params.viewportHeight > 0
      ? params.viewportHeight
      : 0;
  const maxScrollTop = Math.max(0, totalHeight - viewportHeight);
  const rawScrollTop = Number.isFinite(params.scrollTop) ? params.scrollTop : 0;
  const scrollTop = Math.min(Math.max(0, rawScrollTop), maxScrollTop);

  const firstVisible = Math.floor(scrollTop / rowHeight);
  const lastVisibleExclusive =
    viewportHeight > 0
      ? Math.ceil((scrollTop + viewportHeight) / rowHeight)
      : firstVisible;

  const startIndex = Math.max(0, firstVisible - overscan);
  const endIndex = Math.min(totalCount, lastVisibleExclusive + overscan);

  return {
    startIndex,
    endIndex,
    topSpacerHeight: startIndex * rowHeight,
    bottomSpacerHeight: (totalCount - endIndex) * rowHeight,
    totalHeight,
  };
}

export function computeScrollTopForIndex(
  index: number,
  rowHeight: number,
  scrollTop: number,
  viewportHeight: number,
  totalCount: number,
): number {
  const safeCount = Math.max(0, Math.floor(totalCount));
  if (
    safeCount === 0 ||
    !Number.isFinite(rowHeight) ||
    rowHeight <= 0 ||
    !Number.isFinite(viewportHeight) ||
    viewportHeight <= 0
  ) {
    return 0;
  }

  const clampedIdx = Math.min(Math.max(0, Math.floor(index)), safeCount - 1);
  const maxScrollTop = Math.max(0, safeCount * rowHeight - viewportHeight);
  const currentScroll = Math.min(
    Math.max(0, Number.isFinite(scrollTop) ? scrollTop : 0),
    maxScrollTop,
  );
  const rowTop = clampedIdx * rowHeight;
  const rowBottom = rowTop + rowHeight;

  if (rowTop < currentScroll) {
    return rowTop;
  }
  if (rowBottom > currentScroll + viewportHeight) {
    return Math.min(maxScrollTop, rowBottom - viewportHeight);
  }
  return currentScroll;
}

export function findParentFlatIndex(
  flatNodes: readonly FileTreeNode[],
  index: number,
): number {
  const node = flatNodes[index];
  if (!node || node.parentId === null) return -1;
  const targetId = node.parentId;
  for (let i = index - 1; i >= 0; i -= 1) {
    if (flatNodes[i].id === targetId) return i;
  }
  return -1;
}
