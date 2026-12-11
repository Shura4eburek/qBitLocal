import type { FileEntry } from './api';

export interface FileTreeNode {
  id: string;
  name: string;
  isDir: boolean;
  depth: number;
  size: number;
  /** Original index in InvitePreviewDto.files (only for leaf files). */
  fileIndex?: number;
  /** All descendant file indices (for folders) or [fileIndex] (for files). */
  leafIndices: number[];
  children: FileTreeNode[];
}

interface BuildDir {
  id: string;
  name: string;
  dirs: Map<string, BuildDir>;
  files: FileTreeNode[];
}

export function buildFileTree(files: FileEntry[]): FileTreeNode[] {
  const root: BuildDir = { id: '', name: '', dirs: new Map(), files: [] };

  files.forEach((entry, index) => {
    const normalized = entry.path.replace(/\\/g, '/').replace(/^\/+/, '');
    const parts = normalized.split('/').filter(Boolean);
    const fileName = parts.pop() ?? entry.path;

    let current = root;
    let prefix = '';
    for (const dirName of parts) {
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
      isDir: false,
      depth: parts.length,
      size: entry.size,
      fileIndex: index,
      leafIndices: [index],
      children: [],
    });
  });

  function finalize(dir: BuildDir, depth: number): FileTreeNode[] {
    const dirNodes: FileTreeNode[] = [];
    const sortedDirs = [...dir.dirs.values()].sort((a, b) => a.name.localeCompare(b.name));

    for (const sub of sortedDirs) {
      const children = finalize(sub, depth + 1);
      const leafIndices: number[] = [];
      let size = 0;
      for (const child of children) {
        size += child.size;
        leafIndices.push(...child.leafIndices);
      }
      dirNodes.push({
        id: sub.id,
        name: sub.name,
        isDir: true,
        depth,
        size,
        leafIndices,
        children,
      });
    }

    const sortedFiles = [...dir.files]
      .sort((a, b) => a.name.localeCompare(b.name))
      .map((node) => ({ ...node, depth }));

    return [...dirNodes, ...sortedFiles];
  }

  return finalize(root, 0);
}

export function flattenFileTree(
  nodes: FileTreeNode[],
  collapsedDirs: ReadonlySet<string>,
): FileTreeNode[] {
  const result: FileTreeNode[] = [];
  const visit = (list: FileTreeNode[]) => {
    for (const node of list) {
      result.push(node);
      if (node.isDir && !collapsedDirs.has(node.id)) {
        visit(node.children);
      }
    }
  };
  visit(nodes);
  return result;
}
