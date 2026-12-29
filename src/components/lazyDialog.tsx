import { type ComponentType, lazy, Suspense, useEffect, useState } from "react";

/** Preserve close animations and pending actions after the first open. */
export function useFirstOpen(open: boolean) {
  const [mounted, setMounted] = useState(open);
  useEffect(() => {
    if (open) setMounted(true);
  }, [open]);
  return open || mounted;
}

export function lazyDialog<Props extends { open: boolean }>(
  load: () => Promise<ComponentType<Props>>,
) {
  const Dialog = lazy(async () => ({ default: await load() }));
  return function DeferredDialog(props: Props) {
    if (!useFirstOpen(props.open)) return null;
    return (
      <Suspense fallback={null}>
        <Dialog {...props} />
      </Suspense>
    );
  };
}
