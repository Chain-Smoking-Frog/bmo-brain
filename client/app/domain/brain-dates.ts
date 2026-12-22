// A moment as the screen writes it: the day alone, or the day and the time.

export function day(at: number): string {
  return new Date(at).toLocaleDateString();
}

export function stamp(at: number): string {
  return new Date(at).toLocaleString();
}
