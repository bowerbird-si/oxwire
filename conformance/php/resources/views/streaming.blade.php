<div>
    <button id="stream" wire:click="stream_answer">Stream</button>
    <button id="session" wire:click="session_check">Session</button>
    <button id="download" wire:click="stream_download">Download</button>
    <output id="result">{{ $result }}</output>
    <span id="primary" wire:stream="answer">first </span>
    <span id="secondary">second </span>
    <span id="summary" wire:ref="summary">replace</span>
</div>
