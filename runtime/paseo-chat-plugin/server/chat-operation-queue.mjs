// Confirmed operations run in order, independently of the renderer.
// A lost acknowledgment never causes an automatic retry.
export class ChatOperationQueue {
  #jobs=new Map();#running=false;#closed=false;
  constructor(execute){this.execute=execute;}
  #active(){return [...this.#jobs.values()].filter(j=>j.state==='queued'||j.state==='running');}
  conflicts(targets){const keys=new Set(targets.map(t=>`${t.hostId}:${t.agentId}`));return this.#active().some(j=>j.targets.some(t=>keys.has(`${t.hostId}:${t.agentId}`)));}
  enqueue(id,request){
    if(this.#closed)throw Error('Очередь недоступна.');
    if(this.#jobs.has(id))throw Error('Подтверждение уже использовано.');
    if(this.#active().length>=20)throw Error('Очередь заполнена.');
    if(this.conflicts(request.targets))throw Error('Чат уже находится в очереди.');
    const targets=request.targets.map(t=>({hostId:t.hostId,agentId:t.agentId,title:t.title}));
    this.#jobs.set(id,{id,action:request.action,title:targets.at(-1).title,targets,state:'queued',request,finishedAt:null});
    this.#prune();void this.#drain();return {queued:true,id};
  }
  #prune(){const now=Date.now();for(const [id,j] of this.#jobs)if(j.finishedAt&&now-j.finishedAt>600000)this.#jobs.delete(id);const done=[...this.#jobs.values()].filter(j=>j.finishedAt);for(const j of done.slice(0,Math.max(0,done.length-30)))this.#jobs.delete(j.id);}
  async #drain(){
    if(this.#running||this.#closed)return;this.#running=true;
    try{while(!this.#closed){
      const job=[...this.#jobs.values()].find(j=>j.state==='queued');if(!job)break;
      job.state='running';try{const result=await this.execute(job.request);job.affected=result.affected;job.state='complete';}catch(error){job.error=error instanceof Error?error.message:'Операция не подтверждена. Проверь список.';job.state='failed';}finally{delete job.request;job.finishedAt=Date.now();this.#prune();}
    }}finally{this.#running=false;}
  }
  snapshot(){this.#prune();return [...this.#jobs.values()].map(({request,finishedAt,...j})=>({...j,targets:j.targets.map(t=>({...t}))}));}
  close(){this.#closed=true;for(const job of this.#jobs.values())if(job.state==='queued'){job.state='failed';job.error='Очередь остановлена; операция не запускалась.';job.finishedAt=Date.now();delete job.request;}}
}
