// Renode clock/registration adapters. Divider arithmetic and CYCCNT live in Rust.
using System;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Collections.Generic;
using Antmicro.Renode.Core;
using Antmicro.Renode.Core.Structure;
using Antmicro.Renode.Peripherals;
using Antmicro.Renode.Peripherals.Bus;
using Antmicro.Renode.Peripherals.Timers;

namespace Antmicro.Renode.Peripherals.Miscellaneous
{
    public interface IDaisyKernelClockSink { void RefreshClock(); }
    public sealed class DaisyRcc : IDoubleWordPeripheral, IKnownSize, IRegisterablePeripheral<IPeripheral, EnumRegistrationPoint<STM32H7_RCC.RegistrationPeripheralAlias>>
    {
        [UnmanagedFunctionPointer(CallingConvention.Cdecl)] private delegate ulong AdvanceNative(IntPtr state, uint cr1, uint frcr, ulong ns);
        [UnmanagedFunctionPointer(CallingConvention.Cdecl)] private delegate uint RateNative(IntPtr state, uint cr1, uint frcr, out ulong numerator, out ulong denominator);
        [UnmanagedFunctionPointer(CallingConvention.Cdecl)] private delegate ulong DomainNative(IntPtr state,uint domain);
        [UnmanagedFunctionPointer(CallingConvention.Cdecl)] private delegate ulong DwtNative(IntPtr state, ulong offset, uint value, uint write, ulong now);
        [UnmanagedFunctionPointer(CallingConvention.Cdecl)] private delegate uint SaveNative(IntPtr state, IntPtr sai, uint cr1, uint frcr, [MarshalAs(UnmanagedType.LPUTF8Str)] string path);
        public DaisyRcc(IMachine machine, string libraryPath, IHasDivisibleFrequency systick = null)
        {
            this.machine=machine;
            this.systick=systick;
            original=new STM32H7_RCC(machine,systick,hseFrequency:16000000);
            native=new DaisyNative(libraryPath,13,0x400);
            var library=NativeLibrary.Load(libraryPath);
            advance=Marshal.GetDelegateForFunctionPointer<AdvanceNative>(NativeLibrary.GetExport(library,"daisy_clock_advance"));
            rate=Marshal.GetDelegateForFunctionPointer<RateNative>(NativeLibrary.GetExport(library,"daisy_clock_rate_ratio"));
            domain=Marshal.GetDelegateForFunctionPointer<DomainNative>(NativeLibrary.GetExport(library,"daisy_clock_domain"));
            dwt=Marshal.GetDelegateForFunctionPointer<DwtNative>(NativeLibrary.GetExport(library,"daisy_clock_dwt"));
            save=Marshal.GetDelegateForFunctionPointer<SaveNative>(NativeLibrary.GetExport(library,"daisy_clock_save_capture"));
        }
        private bool Owned(long offset) { return offset==0x2c || (offset>=0x34 && offset<=0x44) || offset==0x4c || offset==0x50; }
        // Forward C1 enable aliases to the same Renode registration callbacks.
        private static long EnableRegisterOffset(long offset) => offset>=0x134 && offset<=0x154 ? offset-0x60 : offset;
        public uint ReadDoubleWord(long offset) { lock(sync) {
            offset=EnableRegisterOffset(offset);
            return Owned(offset) ? native.ReadDoubleWord(offset) : original.ReadDoubleWord(offset);
        } }
        public void WriteDoubleWord(long offset, uint value)
        {
            lock(sync) {
                offset=EnableRegisterOffset(offset);
                Dwt(0,0,2);
                native.WriteDoubleWord(offset,value);
                if(!Owned(offset)) { original.WriteDoubleWord(offset,value); native.WriteDoubleWord(offset,original.ReadDoubleWord(offset)); }
                PropagateClocks();
            }
        }
        public uint Frames(uint cr1,uint frcr,ulong ns) { lock(sync) { ulong result=advance(native.State,cr1,frcr,ns); if(result>>32 != 0) throw new InvalidOperationException("Unsupported SAI clock configuration"); return (uint)result; } }
        public (ulong,ulong) ExactRate(uint cr1,uint frcr) {
            lock(sync) {
                if(rate(native.State,cr1,frcr,out ulong numerator,out ulong denominator)!=0)
                    throw new InvalidOperationException("Invalid SAI capture clock");
                return (numerator,denominator);
            }
        }
        public uint Dwt(ulong offset,uint value,uint write) {
            lock(sync) {
                if(machine.SystemBus.TryGetCurrentCPU(out var cpu)) cpu.SyncTime();
                ulong result=dwt(native.State,offset,value,write,machine.ElapsedVirtualTime.TimeElapsed.TotalNanoseconds);
                if(result>>32 != 0) throw new InvalidOperationException("Unsupported DWT/core clock configuration");
                return (uint)result;
            }
        }
        public void TraceEnable(bool enabled) { Dwt(0,enabled ? 1U:0U,3); }
        public void SaveCapture(IntPtr sai,uint cr1,uint frcr,string path) { lock(sync) { if(save(native.State,sai,cr1,frcr,path)!=0) throw new InvalidOperationException("Cannot save clock evidence"); } }
        public void Register(IPeripheral peripheral,EnumRegistrationPoint<STM32H7_RCC.RegistrationPeripheralAlias> point) {
            original.Register(peripheral,point);
            string name=point.Name.ToString();
            // Register the physical FMC gate/reset connection with Renode.
            // The Rust RCC state starts with the AHB3 clock gate disabled.
            if(name=="FMC") machine.SystemBus.SetPeripheralEnabled(peripheral,false);
            uint group=name is "TIM2" or "TIM3" or "TIM4" or "TIM5" or "TIM6" or "TIM7" or "TIM12" or "TIM13" or "TIM14" ? 6U : name is "TIM1" or "TIM8" or "TIM15" or "TIM16" or "TIM17" ? 7U : 0U;
            if(group!=0 && peripheral is IHasFrequency counter)
                timers.Add(peripheral,(group,TimerClocks(counter)));
            if(peripheral is IDaisyKernelClockSink sink) { clockSinks.Add(sink);sink.RefreshClock(); }
        }
        public void Unregister(IPeripheral peripheral) { original.Unregister(peripheral); timers.Remove(peripheral);if(peripheral is IDaisyKernelClockSink sink) clockSinks.Remove(sink); }
        // Renode's instruction budget must follow the Rust RCC core clock too.
        // This does not turn its one-instruction pacing into M7 cycle timing.
        public void ConnectCpuClock(Action<ulong> sink) {
            lock(sync) {
                coreClock=sink;
                RestoreAhb4AndApb4Gates();
                PropagateClocks();
            }
        }
        private void RestoreAhb4AndApb4Gates() {
            // Renode reads these enable bits from the bus registration state.
            // Apply the STM32 reset values after registration and on reset.
            original.WriteDoubleWord(0xe0,native.ReadDoubleWord(0xe0));
            original.WriteDoubleWord(0xf4,native.ReadDoubleWord(0xf4));
        }
        private void PropagateClocks() {
            ulong core=domain(native.State,0);
            if(core==ulong.MaxValue) throw new InvalidOperationException("Invalid core clock");
            if(core!=0 && systick!=null) systick.Frequency=core;
            if(core!=0) coreClock?.Invoke(core);
            foreach(var timer in timers.Values) {
                ulong hz=domain(native.State,timer.Domain);
                if(hz==ulong.MaxValue) throw new InvalidOperationException("Invalid timer clock");
                if(hz!=0) foreach(var clock in timer.Clocks) clock.Frequency=hz;
            }
            foreach(var sink in clockSinks) sink.RefreshClock();
        }
        private static IHasFrequency[] TimerClocks(IHasFrequency counter) {
            if(!(counter is STM32_Timer)) return new[]{counter};
            // Pinned Renode only changes the parent LimitTimer frequency.
            // Its capture/compare LimitTimers share the same kernel clock.
            var channels=typeof(STM32_Timer).GetField("channels",BindingFlags.Instance|BindingFlags.NonPublic);
            if(!(channels?.GetValue(counter) is Array states))
                throw new InvalidOperationException("Pinned STM32 timer channel layout changed");
            var clocks=new IHasFrequency[states.Length+1];
            clocks[0]=counter;
            for(int i=0;i<states.Length;i++) {
                var channel=states.GetValue(i);
                if(!(channel?.GetType().GetField("Timer")?.GetValue(channel) is IHasFrequency clock))
                    throw new InvalidOperationException("Pinned STM32 compare timer layout changed");
                clocks[i+1]=clock;
            }
            return clocks;
        }
        public void Reset() {
            lock(sync) {
                original.Reset();
                native.Reset();
                RestoreAhb4AndApb4Gates();
                PropagateClocks();
            }
        }
        public long Size => 0x400;
        public IntPtr NativeState => native.State;
        public uint WithState(Func<IntPtr,uint> operation) {lock(sync) return operation(native.State);}
        private readonly object sync=new object();
        private readonly IMachine machine;
        private readonly STM32H7_RCC original;
        private readonly DaisyNative native;
        private readonly AdvanceNative advance;
        private readonly RateNative rate;
        private readonly DomainNative domain;
        private readonly IHasDivisibleFrequency systick;
        private Action<ulong> coreClock;
        private readonly Dictionary<IPeripheral,(uint Domain,IHasFrequency[] Clocks)> timers=new Dictionary<IPeripheral,(uint,IHasFrequency[])>();
        private readonly HashSet<IDaisyKernelClockSink> clockSinks=new HashSet<IDaisyKernelClockSink>();
        private readonly DwtNative dwt;
        private readonly SaveNative save;
    }
    public sealed class DaisyDwt : IDoubleWordPeripheral, IKnownSize
    {
        public DaisyDwt(IMachine machine,DaisyRcc rcc) { this.rcc=rcc; original=new DWT(machine,1); }
        public uint ReadDoubleWord(long offset) { return offset==0 || offset==4 || offset==0xfb4 ? rcc.Dwt((ulong)offset,0,0) : original.ReadDoubleWord(offset); }
        public void WriteDoubleWord(long offset,uint value) { if(offset==0 || offset==4 || offset==0xfb0) rcc.Dwt((ulong)offset,value,1); else original.WriteDoubleWord(offset,value); }
        public void Reset() { original.Reset(); }
        public long Size => 0x1000;
        private readonly DaisyRcc rcc;
        private readonly DWT original;
    }
}
