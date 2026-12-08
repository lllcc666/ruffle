package {
import flash.display.MovieClip;
import flash.events.Event;
import flash.events.EventDispatcher;
public class Test extends MovieClip {
    private var dispatcher:EventDispatcher = new EventDispatcher();
    private var nested:Boolean = false;
    private var changed:Boolean = false;
    private var a:Function;
    private var b:Function;
    private var c:Function;
    private var d:Function;
    private var extra:Function;
    public function Test() {
        a = onA; b = onB; c = onC; d = onD; extra = onExtra;
        trace("empty=" + dispatcher.hasEventListener("unused"));
        dispatcher.removeEventListener("unused", a);
        dispatcher.addEventListener("ping", a, false, 10);
        dispatcher.addEventListener("ping", b, false, 5);
        dispatcher.addEventListener("ping", c, false, 0);
        dispatcher.addEventListener("ping", d, false, -5);
        dispatcher.addEventListener("ping", c, false, 100);
        trace("first");
        dispatcher.dispatchEvent(new Event("ping"));
        trace("second");
        dispatcher.dispatchEvent(new Event("ping"));
        dispatcher.removeEventListener("ping", a);
        dispatcher.removeEventListener("ping", b);
        dispatcher.removeEventListener("ping", c);
        dispatcher.removeEventListener("ping", d);
        dispatcher.removeEventListener("ping", extra);
        trace("cleared=" + dispatcher.hasEventListener("ping"));
        var stopTarget:EventDispatcher = new EventDispatcher();
        stopTarget.addEventListener("stop", stopFirst, false, 1);
        stopTarget.addEventListener("stop", stopSecond);
        trace("stop.return=" + stopTarget.dispatchEvent(new Event("stop")));
    }
    private function state():String { return nested ? "nested" : "outer"; }
    private function onA(e:Event):void {
        trace("A:" + state());
        if (!changed) {
            changed = true;
            dispatcher.removeEventListener("ping", b);
            dispatcher.addEventListener("ping", extra, false, -1);
            trace("during=" + dispatcher.hasEventListener("ping"));
            nested = true;
            dispatcher.dispatchEvent(new Event("ping"));
            nested = false;
        }
    }
    private function onB(e:Event):void { trace("B:" + state()); }
    private function onC(e:Event):void { trace("C:" + state()); }
    private function onD(e:Event):void { trace("D:" + state()); }
    private function onExtra(e:Event):void { trace("E:" + state()); }
    private function stopFirst(e:Event):void { trace("stop.first"); e.stopImmediatePropagation(); }
    private function stopSecond(e:Event):void { trace("stop.second"); }
}
}
