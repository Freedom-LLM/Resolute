export function noun(count: number, one: string, many = one + 's'): string {
  return count === 1 ? one : many
}

export function plural(count: number, one: string, many = one + 's'): string {
  return `${count.toLocaleString()} ${noun(count, one, many)}`
}
