<?php

new class extends Livewire\Component {
    public int $count = 0;
    public bool $show = false;

    public function increment()
    {
        $this->count++;
        $this->show = true;
    }
};
?>

<div>
    <button id="increment" wire:click="increment">Increment</button>
    <output id="count">{{ $count }}</output>
    <span id="module-result">waiting</span>
    @if($show)@livewire('fixture::late-panel', [], key('late-fixture'))@endif
</div>

<script>
    this.$el.querySelector('#module-result').textContent = 'ready-' + this.count;
</script>

<style>
    output { color: rgb(1, 2, 3); }
</style>

<style global>
    #module-outside { color: rgb(4, 5, 6); }
</style>
