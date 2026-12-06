<?php

namespace OxwireOracle;

use Livewire\Attributes\On;
use Livewire\Component;

final class Events extends Component
{
    public int $count = 0;
    public int $topic = 7;
    public array $suffixes = [null];

    protected function getListeners(): array
    {
        return ["runtime.{$this->topic}" => 'ping', 'notice.{topic}.{count}' => 'ping'];
    }

    public function publish(): void
    {
        $this->dispatch("notice.{$this->topic}.{$this->count}", amount: 2)->self();
    }

    public function targeted(): void
    {
        $this->dispatch('delivery', 3)->to(EventReceiver::class);
    }

    public function reference(): void
    {
        $this->dispatch('ping')->ref('sink');
    }

    public function element(): void
    {
        $this->dispatch('ping')->el('#sink');
    }

    #[On('notice.{topic}.{count}')]
    public function receive(int $amount): void
    {
        $this->count += $amount;
    }

    #[On('echo:public,Notice')]
    #[On('echo-private:private,Notice')]
    #[On('echo-presence:presence,Notice')]
    public function receiveBroadcast(array $notice): void
    {
        $this->count += $notice['amount'];
    }

    #[On('nullable.{suffixes.0}')]
    public function receive_nullable(): void
    {
        $this->count++;
    }

    public function ping(): void
    {
        $this->count++;
    }

    public function render()
    {
        return view('events');
    }
}
