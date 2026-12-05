<script lang="ts">
  import { goto, invalidateAll } from '$app/navigation';
  import { page } from '$app/state';
  import { rpc } from '$lib/api';
  import PageHeader from '$lib/components/page-header.svelte';
  import PageContent from '$lib/components/page-content.svelte';
  import InformationCard from '$lib/components/information-card.svelte';
  import { Button } from '$lib/components/ui/button';
  let { data } = $props();
  let objective = $state(''), paths = $state(''), repositoryId = $state('');
  let busy = $state(false), message = $state('');
  let selected = $state.raw<any>(null), plan = $state.raw<any>(null), attempt = $state.raw<any>(null);
  let runReview = $state.raw<any>(null), publicationReview = $state.raw<any>(null), prior = $state.raw<any>(null);
  let repo = $derived(data.repositories.find(r => r.id === repositoryId) ?? data.repositories[0]);
  let conversation = $derived({ ...data.scope, conversationId: data.conversationId });
  let taskScope = $derived({ ...conversation, taskId: selected?.id });
  let key = crypto.randomUUID();
  async function act(work: () => Promise<void>) {
    if (busy) return;
    busy = true; message = '';
    try { await work(); key = crypto.randomUUID(); }
    catch (e) { message = e instanceof Error ? e.message : 'The request could not be completed.'; }
    finally { busy = false; }
  }
  function clearSelection() { selected = null; plan = null; attempt = null; runReview = null; publicationReview = null; }
  async function choose(id: string) {
    clearSelection(); prior = null;
    const url = new URL(page.url.href); url.searchParams.set('conversation', id); await goto(url);
  }
  async function submit() {
    const files = [...new Set(paths.split('\n').map(p => p.trim()).filter(Boolean))];
    if (!repo || !objective.trim() || !files.length) throw Error('Choose a repository and enter the change and file paths.');
    const title = objective.trim().split('\n')[0].slice(0, 120);
    await rpc('AssociateProjectRepository', {...data.scope, repositoryId:repo.id, idempotencyKey:'select-'+data.scope.projectId+'-'+repo.id});
    const id = data.conversationId || (await rpc('CreateConversation', {...data.scope, title, idempotencyKey:'conversation-'+key})).conversation.id;
    const scope = 'Only the listed files may change.';
    const task = { key:'change', objective:objective.trim(), scope, outOfScope:'Other files and incoming events.', acceptanceCriteria:[objective.trim()], repository:'https://github.com/'+repo.fullName+'.git', sourceRef:'refs/heads/'+(prior?.branch ?? repo.defaultBranch), sourcePaths:files, executionLimits:'One coding run subject to separate approval.' };
    const result = await rpc('CreatePlan', { ...data.scope, conversationId:id, idempotencyKey:'request-'+key, followsPlanId: prior?.planId ?? '', content:{title,objective:task.objective,scope,tasks:[task]} });
    await choose(id); await invalidateAll(); plan=result.version; objective=''; paths='';
  }
  async function inspectTask(task: any) {
    clearSelection(); selected=task;
    const s = {...conversation,taskId:task.id};
    const prep=(await rpc('GetTaskExecution',s)).preparation;
    if (prep?.attemptId) attempt=(await rpc('GetTaskAttempt',{...s,attemptId:prep.attemptId})).attempt;
    else if (prep?.blockers?.length) message=prep.blockers.join(', ');
  }
  async function continuePr() {
    const p = attempt.publication;
    const found = data.repositories.find(r => 'https://github.com/'+r.fullName+'.git'===p.repository);
    if (!found) throw Error('Attach this repository to the project before continuing.');
    repositoryId=found.id; prior={branch:p.branch, number:p.prNumber,planId:selected.planId};
    paths=selected.specification.sourcePaths.join('\n'); clearSelection();
    document.getElementById('objective')?.focus();
  }
</script>

<PageHeader eyebrow={data.project.displayName} title="Change requests" />
<PageContent>
  {#if message}<p role="status">{message}</p>{/if}
  {#if data.conversations.length}
    <label>Conversation <select value={data.conversationId} disabled={busy} onchange={e=>act(()=>choose(e.currentTarget.value))}>
      {#each data.conversations as c (c.id)}<option value={c.id}>{c.title}</option>{/each}
    </select></label>
  {/if}
  <InformationCard title={prior ? 'Continue PR #'+prior.number : 'Request a change'}>
    {#if data.repositories.length}
      <form onsubmit={e=>{e.preventDefault();act(submit);}}>
        <label>Repository <select value={repo?.id} disabled={!!prior || busy} onchange={e=>repositoryId=e.currentTarget.value}>
          {#each data.repositories as r (r.id)}<option value={r.id}>{r.fullName}</option>{/each}
        </select></label>
        <label for="objective">What should change?</label><textarea id="objective" bind:value={objective} maxlength="2048" required></textarea>
        <label for="paths">Files the worker may read and edit, one path per line</label><textarea id="paths" bind:value={paths} required></textarea>
        <div><Button type="submit" disabled={busy}>Create plan for review</Button>
        {#if prior}<Button variant="outline" type="button" onclick={()=>prior=null}>Start from the default branch</Button>{/if}</div>
      </form>
    {:else}<p>Make an Ayni-configured repository available in workspace settings to create a request.</p>{/if}
  </InformationCard>
  {#if data.plans.length}
    <InformationCard title="Plans">
      {#each data.plans as p (p.id)}
        <p><Button variant="link" disabled={busy} onclick={()=>act(async()=>{clearSelection();plan=(await rpc('GetPlanVersion',{...conversation,planId:p.id})).version;})}>{p.title}</Button> {p.approvalId ? 'Approved' : 'Awaiting approval'}</p>
      {/each}
      {#if plan}
        <h3>{plan.content.title}</h3>
        {#each plan.content.tasks as task (task.key)}
          <p>{task.objective}</p><p>{task.repository} · {task.sourceRef}</p><p>{task.sourcePaths?.join(', ')}</p>
        {/each}
        {#if !data.plans.find((p:any)=>p.id===plan.planId)?.approvalId}
          <Button disabled={busy} onclick={()=>act(async()=>{await rpc('ApprovePlan',{...conversation,planId:plan.planId,expectedVersionId:plan.id,contentDigest:plan.contentDigest,idempotencyKey:'approve-'+plan.id});await invalidateAll();})}>Approve plan</Button>
        {/if}
      {/if}
    </InformationCard>
  {/if}
  {#if data.tasks.length}
    <InformationCard title="Coding and pull requests">
      {#each data.tasks as task (task.id)}
        <p><Button variant="link" disabled={busy} onclick={()=>act(()=>inspectTask(task))}>{task.specification.objective}</Button></p>
      {/each}
      {#if selected}
        <h3>{selected.specification.objective}</h3>
        {#if !attempt}
          {#if runReview}
            <p>{runReview.inputs.sourceRef} at <code>{runReview.inputs.sourceCommit}</code></p><p>Verified image <code>{runReview.inputs.runtimeImage}</code></p>
            <p>Limits: {runReview.inputs.maxSeconds / 60} minutes and {runReview.inputs.maxTokens} tokens.</p>
            <Button disabled={busy} onclick={()=>act(async()=>{const r=await rpc('StartReviewedTask',{task:taskScope,review:runReview,idempotencyKey:'run-'+selected.id+'-'+runReview.inputs.sourceCommit});if(r.preparation?.blockers?.length)throw Error(r.preparation.blockers.join(', '));await inspectTask(selected);})}>Approve and run code</Button>
          {:else}<Button disabled={busy} onclick={()=>act(async()=>{runReview=await rpc('ReviewTaskRun',taskScope);})}>Review coding run</Button>{/if}
        {:else}
          <p>Run {attempt.state} · Checks {attempt.quality?.state ?? 'pending'}</p>
          {#if attempt.safeReason || attempt.quality?.safeReason}<p>{attempt.safeReason ?? attempt.quality.safeReason}</p>{/if}
          {#if attempt.patch}<pre>{attempt.patch}</pre>{/if}
          {#if attempt.publication?.prUrl}
            <a href={attempt.publication.prUrl}>Open PR #{attempt.publication.prNumber}</a>
            {#if ['open','draft'].includes(attempt.publication.prState)}<Button disabled={busy} onclick={()=>act(continuePr)}>Continue on this PR</Button>{/if}
          {:else if attempt.publication && attempt.publication.state !== 'blocked'}
            <p>Publication {attempt.publication.state}</p>
          {:else if attempt.quality?.state==='passed' && attempt.patch}
            {#if attempt.publication}<p>{attempt.publication.safeReason}</p>{/if}
            {#if publicationReview}
              <p>{publicationReview.repository} · {publicationReview.branch} → {publicationReview.base_branch}</p>
              <Button disabled={busy} onclick={()=>act(async()=>{await rpc('StartTaskPublication',publicationReview.request);await inspectTask(selected);})}>{attempt.publication ? 'Recheck existing PR' : publicationReview.existing_pr_number ? 'Approve update to PR #'+publicationReview.existing_pr_number : 'Approve draft PR'}</Button>
            {:else}<Button disabled={busy} onclick={()=>act(async()=>{publicationReview=await rpc('ReviewTaskPublication',{...taskScope,attemptId:attempt.attemptId});})}>Review publication</Button>{/if}
          {/if}
          <Button variant="outline" disabled={busy} onclick={()=>act(()=>inspectTask(selected))}>Refresh status</Button>
        {/if}
      {/if}
    </InformationCard>
  {/if}
</PageContent>

<style>
  form {display:grid;gap:.7rem} label,h3 {font-weight:600} select,textarea {border:1px solid var(--border);border-radius:.4rem;padding:.45rem;background:var(--background);color:var(--foreground)} textarea {width:100%;min-height:4rem} p {margin:.5rem 0;overflow-wrap:anywhere} pre {padding:1rem;overflow:auto;background:var(--muted);max-height:24rem} a {text-decoration:underline;margin-right:.8rem} h3 {margin-top:1rem}
</style>
