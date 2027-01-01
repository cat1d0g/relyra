// The owner diagnostic is a point-in-time filesystem check, not a live link.
export function endpointStatusLabel(snapshot){
 if(!snapshot)return 'Состояние локального socket не проверено.';
 const result=snapshot.status==='pinned'?'Локальный socket был найден и проверен. Соединения и проверки живых инструментов не было.':snapshot.status==='not-configured'?'На момент проверки Runtime был запущен без отдельного каталога endpoint.':snapshot.status==='unavailable'?'На момент проверки локальный socket отсутствовал или не прошёл проверку пути и прав.':null;
 if(!result)return 'Состояние локального socket не проверено.';
 return 'Последний ответ ('+snapshot.receivedAt+'): '+result+' Это не текущий статус соединения.';
}
