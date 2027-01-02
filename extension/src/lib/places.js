// Where recordings are put, and how much each place takes without paying, read from its own help pages in December 2026. Megabytes are
// decimal, so that both readings of "10 MB" are met. Mail grows by a third on its way, so the 25 MB of mailboxes count as 18.
const MB = 1e6;
const PLACES = [
  ['github.com', 'GitHub', 10], ['gitlab.com', 'GitLab', 100], ['mail.google.com', 'Gmail', 18], ['outlook.live.com', 'Outlook', 18], ['app.slack.com', 'Slack', 1000],
  ['discord.com', 'Discord', 10], ['linear.app', 'Linear', 10], ['notion.so', 'Notion', 5], ['notion.com', 'Notion', 5], ['atlassian.net', 'Jira', 1000], ['trello.com', 'Trello', 10],
  ['app.asana.com', 'Asana', 100], ['web.whatsapp.com', 'WhatsApp', 64], ['web.telegram.org', 'Telegram', 2000], ['chat.google.com', 'Google Chat', 200],
  ['app.intercom.com', 'Intercom', 100], ['dev.azure.com', 'Azure DevOps', 60], ['visualstudio.com', 'Azure DevOps', 60], ['basecamp.com', 'Basecamp', 5000],
];
export const LIMITS = [10, 25, 50, 100].map(n => n * MB);

/** {name, limit} of a page address; limit is undefined where none is known. */
export function placeOf(url) {
  let host;
  try { host = new URL(url).hostname; } catch { return null; }
  const [, name, mb] = PLACES.find(([h]) => host === h || host.endsWith('.' + h)) ?? [];
  return { host, name: name ?? host.replace(/^www\./, ''), limit: mb && mb * MB };
}
