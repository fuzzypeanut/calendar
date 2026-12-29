const explanations: Record<string, string> = {
  CALENDAR_BUSY: 'Calendar is busy. Try again in a few seconds.',
  EVENT_LIMIT: 'There is no room for more events. A calendar holds 10,000 and a member 20,000. Delete events that are no longer needed.',
  EXCEPTION_LIMIT: 'There is no room for more changed occurrences. A calendar holds 20,000 and a member 40,000. Delete series that are no longer needed.'
}

/** What to tell the member. The Shell gives the platform's error code as the message. */
export function explain(failure: unknown, otherwise: string) {
  return failure instanceof Error ? explanations[failure.message] ?? failure.message : otherwise
}
