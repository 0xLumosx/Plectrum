use plectrum_kinematics::{JointLimits, Pose, Urdf};
use std::{collections::BTreeMap, f64::consts::FRAC_PI_2};

const GRIPPER: &str = r#"<robot name="synthetic">
<link name="base"/><link name="left"/><link name="right"/><link name="mirror"/>
<joint name="slave" type="prismatic">
  <parent link="base"/><child link="right"/><origin xyz="0 .003 .004"/>
  <mimic joint="relay" multiplier="2" offset="-.002"/>
</joint>
<joint name="drive" type="prismatic">
  <parent link="base"/><child link="left"/><axis xyz="2 0 0"/>
  <limit lower="0" upper=".03" velocity=".2"/>
</joint>
<joint name="relay" type="prismatic">
  <parent link="base"/><child link="mirror"/>
  <mimic joint="drive" multiplier="-.5" offset=".001"/>
</joint></robot>"#;

fn near(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-9, "{a} != {b}");
}

#[test]
fn cascaded_mimic_in_reverse_xml_order_and_signed_lateral_offset() {
    let model = Urdf::parse(GRIPPER).unwrap();
    let q = BTreeMap::from([("drive", 0.006)]);
    assert_eq!(model.active_joints.len(), 1);
    assert_eq!(
        model.active_joints["drive"],
        JointLimits {
            bounds: Some([0., 0.03]),
            velocity: Some(0.2)
        }
    );
    assert_eq!(model.pose("base", &q).unwrap(), Pose::IDENTITY);
    near(model.pose("mirror", &q).unwrap().position_m[0], -0.002);
    near(model.pose("right", &q).unwrap().position_m[0], -0.006);
    let tips = model.tips(["left", "right"], &q).unwrap();
    near(tips.aperture_mm, 13.);
    near(tips.lateral_mm[0], 3.);
    near(tips.lateral_mm[1], 4.);
    assert!(model.pose("right", &BTreeMap::new()).is_err());
    assert!(model.pose("unknown", &q).is_err());
}

#[test]
fn fixed_rpy_then_rotary_axes_transform_link_and_orientation() {
    let model = Urdf::parse(
        r#"<robot name="arm">
    <link name="base"/><link name="shoulder"/><link name="elbow"/><link name="tip"/>
    <joint name="outer" type="continuous"><parent link="base"/><child link="shoulder"/>
      <origin xyz="1 2 3" rpy="1.5707963267948966 0 1.5707963267948966"/>
      <axis xyz="0 0 2"/></joint>
    <joint name="inner" type="revolute"><parent link="shoulder"/><child link="elbow"/>
      <origin xyz="1 0 0"/><axis xyz="0 1 0"/></joint>
    <joint name="mount" type="fixed"><parent link="elbow"/><child link="tip"/>
      <origin xyz="1 0 0"/></joint>
    </robot>"#,
    )
    .unwrap();
    let pose = model
        .pose(
            "tip",
            &BTreeMap::from([("outer", FRAC_PI_2), ("inner", FRAC_PI_2)]),
        )
        .unwrap();
    // Shoulder X maps to +Z, elbow X to -X, elbow Y to -Y.
    for (x, v) in pose.position_m.into_iter().zip([0., 2., 4.]) {
        near(x, v);
    }
    for (x, v) in pose
        .rotation
        .into_iter()
        .flatten()
        .zip([-1., 0., 0., 0., -1., 0., 0., 0., 1.])
    {
        near(x, v);
    }
}

#[test]
fn invalid_link_and_driver_graphs_and_unsupported_motion_are_errors() {
    for (from, to, expected) in [
        ("joint=\"drive\"", "joint=\"slave\"", "mimic cycle"),
        ("joint=\"drive\"", "joint=\"absent\"", "unknown"),
        (
            "parent link=\"base\"",
            "parent link=\"absent\"",
            "unknown parent",
        ),
        (
            "child link=\"left\"",
            "child link=\"absent\"",
            "unknown child",
        ),
        ("parent link=\"base\"", "parent link=\"right\"", "cycle"),
        ("prismatic", "floating", "unsupported"),
        ("prismatic", "planar", "unsupported"),
        ("2 0 0", "0 0 0", "axis"),
    ] {
        let err = Urdf::parse(&GRIPPER.replacen(from, to, 1)).unwrap_err();
        assert!(err.to_string().contains(expected), "{err}");
    }
}
