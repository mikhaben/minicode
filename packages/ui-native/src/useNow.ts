import { useEffect, useState } from 'react';

const MINUTE_MS = 60_000;

export function useNow(): number {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    let timer: ReturnType<typeof setTimeout>;
    const tick = () => { setNow(Date.now()); timer = setTimeout(tick, MINUTE_MS); };
    timer = setTimeout(tick, MINUTE_MS);
    return () => clearTimeout(timer);
  }, []);
  return now;
}
