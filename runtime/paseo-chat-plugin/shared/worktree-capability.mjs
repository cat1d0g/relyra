const descriptions = {
  'no-git': 'В папке нет Git-репозитория.',
  'root-outside': 'Корень Git-репозитория не подключён.',
  'read-only': 'Корень Git доступен только для чтения.',
  'alias-unsupported': 'Для этого рабочего каталога создание worktree пока недоступно.',
  'runtime-unavailable': 'Создание Git worktree в этой версии Runtime пока недоступно.',
  'unavailable': 'Runtime не подтвердил возможность создания Git worktree.',
  'checking': 'Проверяем доступность Git worktree…',
};
export function capabilityFromRpc(result){
  const value=result?.worktreeCapability;
  if(value?.worktree===true&&value.reason==='none')return value;
  return {worktree:false,reason:typeof value?.reason==='string'&&Object.hasOwn(descriptions,value.reason)?value.reason:'unavailable'};
}
export function capabilityMessage(value){
  return descriptions[value?.reason]||descriptions.unavailable;
}
