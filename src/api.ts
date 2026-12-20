import { invoke } from "@tauri-apps/api/core";

const enc = encodeURIComponent;

export function toError(e: unknown): Error {
  if (e instanceof Error) return e;
  if (typeof e === "string") return new Error(e);
  if (e && typeof e === "object" && "message" in e) {
    const msg = (e as { message?: unknown }).message;
    if (typeof msg === "string") return new Error(msg);
  }
  return new Error(String(e ?? "Unknown error"));
}

async function call<T = any>(method: string, seg: string[], query?: Record<string, unknown> | null, body?: unknown): Promise<T> {
  try {
    return await invoke<T>("api", {
      method,
      seg,
      query: query ?? null,
      body: body === undefined ? null : body,
    });
  } catch (e) {
    throw toError(e);
  }
}

const seg = (path: string) => path.split("/").filter(Boolean);

export const api = {
  get: <T = any>(path: string, query?: Record<string, unknown>) => call<T>("GET", seg(path), query ?? null, null),
  post: <T = any>(path: string, body?: unknown) => call<T>("POST", seg(path), null, body ?? {}),
  put: <T = any>(path: string, body?: unknown) => call<T>("PUT", seg(path), null, body ?? {}),
  del: <T = any>(path: string) => call<T>("DELETE", seg(path)),
};

/** Raw upload to the Rust upload commands. */
async function uploadRaw(
  cmd: "upload_file" | "upload_plugin" | "upload_server_zip" | "upload_pack" | "upload_world_zip",
  headers: Record<string, string>,
  file: File,
): Promise<any> {
  try {
    const data = new Uint8Array(await file.arrayBuffer());
    return await invoke(cmd, data, { headers });
  } catch (e) {
    throw toError(e);
  }
}

export const uploadServerFile = (server: string, parent: string, file: File) =>
  uploadRaw(
    "upload_file",
    { "x-server": enc(server), "x-path": enc(parent), "x-filename": enc(file.name) },
    file,
  );

export const uploadPluginFile = (server: string, file: File) =>
  uploadRaw("upload_plugin", { "x-server": enc(server), "x-filename": enc(file.name) }, file);

export const uploadPackFile = (server: string, kind: "datapack" | "resourcepack", file: File) =>
  uploadRaw(
    "upload_pack",
    { "x-server": enc(server), "x-kind": enc(kind), "x-filename": enc(file.name) },
    file,
  );

export const uploadWorldZip = (server: string, file: File) =>
  uploadRaw("upload_world_zip", { "x-server": enc(server), "x-filename": enc(file.name) }, file);

export const uploadServerZip = (file: File, name: string, type?: string, version?: string) =>
  uploadRaw(
    "upload_server_zip",
    {
      "x-name": enc(name.trim()),
      "x-type": enc((type ?? "").trim()),
      "x-version": enc((version ?? "").trim()),
      "x-filename": enc(file.name),
    },
    file,
  );

export const openUrl = (url: string) => api.post("open-url", { url });

export const confirmClose = () => invoke("confirm_close");
