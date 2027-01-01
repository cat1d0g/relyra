import {defineSubscription} from '@getpaseo/plugin';
import {z} from 'zod';
const id=z.string().regex(/^[A-Za-z0-9_.-]{1,128}$/);
// Historical transport outcome only. No queue authority, receipt ID or command.
export const submissionStatus=defineSubscription({
 name:'host-shell.submission-status',
 input:z.object({agentId:id,workspaceId:id}).strict(),
 event:z.object({state:z.enum(['none','submitted','unresolved'])}).strict()
});
