/* Computer use's window UI, one chunk main.ts loads lazily at startup so none of it weighs on the startup bundle: the
   tool rows (tool-trace-computer.ts) and the approval, handoff and busy prompts. */
export * as trace from './tool-trace-computer';
export { installComputerApproval } from './computer-approval';
export { installComputerHandoff } from './computer-handoff';
export { installComputerBusy } from './computer-busy';
