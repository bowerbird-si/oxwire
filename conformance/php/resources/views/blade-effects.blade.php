<div><button id="advance" wire:click="advance">{{ $count }}</button><span id="color-test">Color</span></div>
@script
<script>document.querySelector('#script-runs').append('A')</script>
@endscript
@script
<script>document.querySelector('#script-runs').append('A')</script>
@endscript
@assets
<style id="fixture-initial-css">#color-test { color: rgb(1, 2, 3) }</style>
@endassets
@if($count > 0)
@script
<script>document.querySelector('#script-runs').append('B{{ $count }}')</script>
@endscript
@assets
<style id="fixture-late-css">#color-test { color: rgb({{ 3 + $count }}, 5, 6) }</style>
@endassets
@endif
