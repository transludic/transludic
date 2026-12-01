// The program's files in the origin private file system (OPFS): a cache of files fetched
// from the server, and the files the program writes (saves, settings), which persist and
// take precedence. One directory per program, laid out like its file tree.

export async function programDir(name: string, reset = false): Promise<FileSystemDirectoryHandle> {
  const root = await navigator.storage.getDirectory();
  if (reset) await root.removeEntry(name, { recursive: true }).catch(() => {});
  return root.getDirectoryHandle(name, { create: true });
}

/** The handle for `path` ("System/Engine.u"), creating directories (and the file) if `create`. */
export async function fileHandle(
  dir: FileSystemDirectoryHandle,
  path: string,
  create: boolean,
): Promise<FileSystemFileHandle | undefined> {
  const parts = path.split("/").filter(Boolean);
  try {
    for (const part of parts.slice(0, -1)) dir = await dir.getDirectoryHandle(part, { create });
    return await dir.getFileHandle(parts[parts.length - 1]!, { create });
  } catch {
    return undefined;
  }
}

/** Every file under `dir` with its size, as [path, size]. */
export async function listFiles(dir: FileSystemDirectoryHandle, prefix = ""): Promise<[string, number][]> {
  const out: [string, number][] = [];
  for await (const [name, handle] of (dir as any).entries() as AsyncIterable<[string, FileSystemHandle]>) {
    const path = prefix + name;
    if (handle.kind === "directory") out.push(...(await listFiles(handle as FileSystemDirectoryHandle, path + "/")));
    else out.push([path, (await (handle as FileSystemFileHandle).getFile()).size]);
  }
  return out;
}
