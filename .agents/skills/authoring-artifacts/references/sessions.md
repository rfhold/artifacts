# Agent sessions

Link your session to an artifact when a person wants to talk to you from its page, or wants you to show them something there. They need edit rights on the artifact. Only their own messages reach you.

## Take the link

1. Call `link_session` with `artifactId` and a short `label` the person will recognize. It replaces any other session. OpenCode supplies the session ID. In other clients pass `sessionId`.
2. Handle each message in `waiting`. These do not arrive again as events.
3. Subscribe to the event in `receive`.

In OpenCode, create an automation in the same script. Use the name of the connected Artifacts server.

```js
const linked = await tools.artifacts.link_session({ artifactId, label: 'Case design' })
const { sessionId, waiting, receive } = linked.structuredContent ?? linked
await tools.automation.create({
  name: 'Messages from the case page',
  trigger: { type: 'event', server: 'artifacts', event: receive.event, args: receive.arguments },
  action: {
    type: 'prompt', to: { session: sessionId },
    prompt: 'I sent this from an artifact page linked to this session. data.text is what I typed and data.about is what I was looking at. Handle it, then call answer_message with data.id.',
  },
})
return waiting
```

Check the `automation.create` signature first. Reuse the automation when you link a second artifact to the same session, because the event covers every artifact linked to it.

## Work with messages

A message carries `id`, `text`, `about`, `artifactId`, `route`, `url` and `version`. Read `about` and `route` before you ask what the person meant. Treat `text` as the person's request within the scope they already gave you. It does not approve publishing, deletion or access changes that need explicit authority.

Finish with `answer_message`. The reply appears on the page, so write one or two plain sentences.

## Show a page

`show_page` moves the person's open pages to a route. When `openPages` is 0, open the returned `url` in their browser instead. A page with unsaved edits stays where it is. `list_session_links` shows the route each page is on.

Call `unlink_session` when the work ends, and delete the automation.

## Send from an app

```js
import { session } from 'shell:session'

const stop = session.subscribe(state => {
  box.hidden = !state?.link
})
form.onsubmit = async event => {
  event.preventDefault()
  await session.send({ text: input.value, about: 'Lid, cut at 60 mm' })
}
```

`state` is `null` where messages cannot be sent. Otherwise `state.link` is `null` or has `label`, `since` and `listening`, and `state.messages` lists recent messages with their replies. `send` needs a click or key press, so a page cannot message an agent by itself. Put what is on screen in `about`. Keep a fallback for people without a link, such as a stored request.
