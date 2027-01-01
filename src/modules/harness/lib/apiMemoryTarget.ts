const listeners = new Set<() => void>();

export function subscribeApiMemoryTarget(listener: () => void) {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export function retireApiMemoryTargets() {
  for (const listener of listeners) listener();
}
