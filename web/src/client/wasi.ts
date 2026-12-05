// The part of WASI preview 1 the engine imports, and nothing more: stdin from a buffer, stdout and
// stderr into buffers, a clock, randomness, and exit. One instance answers one request.

const ESUCCESS = 0;
const EBADF = 8;
const ENOSYS = 52;

class Exit {
  constructor(readonly code: number) {}
}

export interface Run {
  code: number;
  stdout: string;
  stderr: string;
  /** Wall time of `_start`, in milliseconds. */
  ms: number;
}

export async function runCommand(module: WebAssembly.Module, stdin: string): Promise<Run> {
  const input = new TextEncoder().encode(stdin);
  let offset = 0;
  const out: Uint8Array[] = [];
  const err: Uint8Array[] = [];
  let memory: WebAssembly.Memory | undefined;
  const view = () => new DataView(memory!.buffer);
  const bytes = () => new Uint8Array(memory!.buffer);

  const iovecs = (ptr: number, len: number) => {
    const v = view();
    const list: [number, number][] = [];
    for (let i = 0; i < len; i++) list.push([v.getUint32(ptr + i * 8, true), v.getUint32(ptr + i * 8 + 4, true)]);
    return list;
  };

  const imports = {
    wasi_snapshot_preview1: {
      args_sizes_get: (argc: number, size: number) => {
        view().setUint32(argc, 0, true);
        view().setUint32(size, 0, true);
        return ESUCCESS;
      },
      args_get: () => ESUCCESS,
      environ_sizes_get: (count: number, size: number) => {
        view().setUint32(count, 0, true);
        view().setUint32(size, 0, true);
        return ESUCCESS;
      },
      environ_get: () => ESUCCESS,
      fd_read: (fd: number, iovs: number, iovsLen: number, nread: number) => {
        if (fd !== 0) return EBADF;
        let total = 0;
        for (const [ptr, len] of iovecs(iovs, iovsLen)) {
          const chunk = input.subarray(offset, offset + len);
          bytes().set(chunk, ptr);
          offset += chunk.length;
          total += chunk.length;
          if (chunk.length < len) break;
        }
        view().setUint32(nread, total, true);
        return ESUCCESS;
      },
      fd_write: (fd: number, iovs: number, iovsLen: number, nwritten: number) => {
        if (fd !== 1 && fd !== 2) return EBADF;
        let total = 0;
        for (const [ptr, len] of iovecs(iovs, iovsLen)) {
          (fd === 1 ? out : err).push(bytes().slice(ptr, ptr + len));
          total += len;
        }
        view().setUint32(nwritten, total, true);
        return ESUCCESS;
      },
      clock_time_get: (_id: number, _precision: bigint, time: number) => {
        // Nanoseconds; performance.now() keeps Instant monotonic, timeOrigin anchors SystemTime.
        view().setBigUint64(time, BigInt(Math.round((performance.timeOrigin + performance.now()) * 1e6)), true);
        return ESUCCESS;
      },
      random_get: (ptr: number, len: number) => {
        for (let i = 0; i < len; i += 65536) crypto.getRandomValues(bytes().subarray(ptr + i, ptr + Math.min(len, i + 65536)));
        return ESUCCESS;
      },
      sched_yield: () => ESUCCESS,
      proc_exit: (code: number) => {
        throw new Exit(code);
      },
    },
  };
  const stub = new Proxy(imports.wasi_snapshot_preview1, {
    get: (target, name: string) => (name in target ? target[name as keyof typeof target] : () => ENOSYS),
  });
  const instance = await WebAssembly.instantiate(module, { wasi_snapshot_preview1: stub });
  memory = instance.exports.memory as WebAssembly.Memory;
  let code = 0;
  const start = performance.now();
  const text = (parts: Uint8Array[]) => new TextDecoder().decode(concat(parts));
  try {
    (instance.exports._start as () => void)();
  } catch (e) {
    if (e instanceof Exit) code = e.code;
    else {
      // A trap: a Rust panic aborts with `unreachable` after writing its message to stderr.
      const said = text(err).trim();
      throw said ? Error(`${said} (${e instanceof Error ? e.message : e})`, { cause: e }) : e;
    }
  }
  const ms = performance.now() - start;
  return { code, stdout: text(out), stderr: text(err), ms };
}

function concat(parts: Uint8Array[]) {
  const all = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
  let at = 0;
  for (const p of parts) {
    all.set(p, at);
    at += p.length;
  }
  return all;
}
