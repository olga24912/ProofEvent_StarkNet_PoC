use starknet::ContractAddress;

#[starknet::contract]
mod event_emitter {
    use super::ContractAddress;

    #[storage]
    struct Storage {}

    #[event]
    #[derive(Drop, starknet::Event)]
    pub enum Event {
        ValueEmitted: ValueEmitted,
    }

    #[derive(Drop, starknet::Event)]
    pub struct ValueEmitted {
        #[key]
        pub from: ContractAddress,
        pub value: felt252,
    }

    #[constructor]
    fn constructor(ref self: ContractState) {
    }

    #[external(v0)]
    fn emit_value(ref self: ContractState, value: felt252) {
        let caller = starknet::get_caller_address();
        self.emit(Event::ValueEmitted(ValueEmitted { from: caller, value }));
    }
}
