<?php

namespace OxwireOracle;

use Livewire\Attributes\Renderless;
use Livewire\Component;

final class Streaming extends Component
{
    public string $result = '';

    #[Renderless]
    public function stream_answer()
    {
        $this->stream(content: e('Olá 🌱 <text>'), name: 'answer');
        $this->stream(content: '<em>two</em>', replace: true, el: '#secondary');
        $this->stream(content: 'three', replace: true, ref: 'summary');
        $this->result = 'résultat';
        session()->put('stream-fixture', 'persisted');
    }

    public function session_check()
    {
        $this->result = session('stream-fixture', '');
    }

    public function stream_download()
    {
        return response()->streamDownload(static function () {
            echo 'one';
            echo 'two';
        }, 'stream.txt', ['Content-Type' => 'text/plain']);
    }

    public function render()
    {
        return view('streaming');
    }
}
