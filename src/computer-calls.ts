/** Whether a tool message's output names a computer call (main.ts computerRedrawn): each message object is scanned
 *  once, then remembered, so a long thread is not rescanned on every draw. */
const calls = new WeakMap<object, boolean>();
export const holdsComputerCall = (message?: { readonly role: string; readonly content: string }): boolean => message?.role === 'tool'
  && (calls.get(message) ?? calls.set(message, message.content.includes('pandacode_computer_')).get(message)!);
