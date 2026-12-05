import { error } from '@sveltejs/kit';
import type { PageServerLoad } from './$types';
import type { Repository } from '$lib/repositories';

export const load: PageServerLoad = async ({ fetch, params, url }) => {
  const scope = { workspaceId: params.workspaceId, projectId: params.id };
  async function read(method: string, inputs: object) {
    const response = await fetch('/api/' + method, { method: 'POST', headers: { 'Content-Type': 'application/json', 'x-console-request': '1' }, body: JSON.stringify(inputs) });
    if (!response.ok) error(503, 'Project requests could not be loaded. Refresh to try again.');
    return response.json();
  }
  async function list(method: string, inputs: object, field: string) {
    const rows = [];
    let afterId = '';
    do {
      const result = await read(method, {...inputs, afterId, limit: 20});
      rows.push(...(result[field] ?? []));
      const next = result.nextAfterId ?? '';
      if (next && next <= afterId) error(503, 'Project request pagination did not advance.');
      afterId = next;
    } while (afterId);
    return rows;
  }
  const [conversations, repositories]: [{id:string;title:string}[], Repository[]] = await Promise.all([
    list('ListConversations', scope, 'conversations'), list('ListProjectRepositories', scope, 'repositories')
  ]);
  const conversationId = url.searchParams.get('conversation') || conversations.at(-1)?.id;
  if (conversationId && !conversations.some(c => c.id === conversationId)) error(404, 'Conversation not found in this project.');
  const conversation = { ...scope, conversationId };
  const [plans, tasks] = conversationId ? await Promise.all([read('ListPlans', conversation), list('ListTasks',conversation,'tasks')]) : [{}, []];
  return { scope, conversationId, conversations, repositories, plans: plans.plans ?? [], tasks };
};
