export function mailboxErrorMessage(
  error: { message?: string } | undefined,
  fallback: string,
): string {
  return error?.message ?? fallback;
}
