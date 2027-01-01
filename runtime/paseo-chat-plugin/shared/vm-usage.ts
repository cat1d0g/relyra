import {defineRpc} from '@getpaseo/plugin';
import {z} from 'zod';
const usageWindow=z.object({label:z.string().max(40),used:z.number().min(0).max(100).nullable()});
export const vmUsageRpc=defineRpc({name:'vm.usage',input:z.object({hostId:z.string().regex(/^srv_[A-Za-z0-9_-]{1,80}$/),vm:z.string().regex(/^lyra-qemu-[a-z0-9][a-z0-9-]{0,28}$/),refresh:z.boolean()}),output:z.object({rows:z.array(z.object({provider:z.string().max(80),label:z.string().max(80),manual:z.boolean(),status:z.string().max(40),windows:z.array(usageWindow).max(12)})).max(32)})});
