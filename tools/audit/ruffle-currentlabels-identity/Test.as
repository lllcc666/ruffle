package {
import flash.display.MovieClip;
import flash.display.Scene;
public class Test extends MovieClip {
    public function Test() {
        addFrameScript(0, firstFrame, 2, secondScene);
    }
    private function firstFrame():void {
        var a:Array = currentLabels;
        var b:Array = currentLabels;
        trace("scene1=" + currentScene.name);
        trace("count1=" + a.length);
        trace("labels1=" + a[0].name + ":" + a[0].frame + "," + a[1].name + ":" + a[1].frame);
        trace("arrayIdentity=" + (a === b));
        trace("labelIdentity=" + (a[0] === b[0]));
        a[0] = null;
        a.pop();
        trace("snapshot=" + b.length + "," + b[0].name + "," + currentLabels.length);
        var s1:Scene = currentScene;
        var s2:Scene = currentScene;
        trace("sceneIdentity=" + (s1 === s2));
        trace("sceneLabelIdentity=" + (s1.labels[0] === s2.labels[0]));
        var all1:Array = scenes;
        var all2:Array = scenes;
        trace("scenesIdentity=" + (all1 === all2));
        trace("sceneEntryIdentity=" + (all1[0] === all2[0]));
        try {
            b[0]["name"] = "changed";
            trace("labelWrite=accepted");
        } catch (e:Error) {
            trace("labelWrite=" + e.name + ":" + e.errorID);
        }
        try {
            var value:* = MovieClip.prototype["currentLabels"];
            trace("prototypeGetter=" + value);
        } catch (e:Error) {
            trace("prototypeGetter=" + e.name + ":" + e.errorID);
        }
        gotoAndStop(3);
    }
    private function secondScene():void {
        var c:Array = currentLabels;
        trace("scene2=" + currentScene.name);
        trace("labels2=" + c[0].name + ":" + c[0].frame + "," + c[1].name + ":" + c[1].frame);
        trace("scene2labels=" + currentScene.labels.length);
        stop();
    }
}
}
